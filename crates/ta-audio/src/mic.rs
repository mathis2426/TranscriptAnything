//! Microphone capture through cpal (WASAPI on Windows, Core Audio on macOS,
//! ALSA on Linux).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use ta_core::audio::{AudioSource, ChunkSink, SourceInfo, Track};
use ta_core::{Error, Result};

use crate::CaptureSource;
use crate::convert::downmix_into;
use crate::devices::{DeviceSelector, cpal_error, device_id, device_name};
use crate::diagnostics::{CaptureEventKind, Diagnostics};
use crate::processor::TrackProcessor;
use crate::worker::{Ready, Worker};

/// Without data for this long, the processing loop wakes up to emit silence.
const POLL: Duration = Duration::from_millis(20);
/// Delay between attempts to reopen a lost device.
const REOPEN_EVERY: Duration = Duration::from_secs(1);

/// Captures a microphone as [`Track::Mic`], mono, 16 kHz.
///
/// The cpal callback only downmixes and forwards blocks over a channel; the
/// resampling, alignment and the [`ChunkSink`] calls happen on the source's
/// own thread, so a slow sink never blocks the audio callback.
pub struct MicSource {
    selector: DeviceSelector,
    info: SourceInfo,
    diagnostics: Diagnostics,
    worker: Option<Worker>,
}

impl MicSource {
    /// Prepares a microphone source. The device is resolved here (to fail
    /// early with a clear message) and opened again by [`AudioSource::start`].
    pub fn new(selector: DeviceSelector) -> Result<Self> {
        let host = cpal::default_host();
        let device = resolve(&host, &selector)?;
        let info = SourceInfo {
            id: device_id(&device).unwrap_or_default(),
            name: device_name(&device),
            track: Track::Mic,
        };
        Ok(Self {
            selector,
            info,
            diagnostics: Diagnostics::new(),
            worker: None,
        })
    }
}

impl AudioSource for MicSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn start(&mut self, sink: ChunkSink) -> Result<()> {
        if self.worker.is_some() {
            return Err(Error::Audio("microphone already started".into()));
        }
        let selector = self.selector.clone();
        let diagnostics = self.diagnostics.clone();
        let epoch = Instant::now();
        let (worker, info) = Worker::spawn("ta-audio-mic", move |stop, ready| {
            run(selector, sink, diagnostics, epoch, stop, ready);
        })?;
        self.info = info;
        self.worker = Some(worker);
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        if let Some(mut worker) = self.worker.take() {
            worker.stop();
        }
        Ok(())
    }
}

impl CaptureSource for MicSource {
    fn diagnostics(&self) -> Diagnostics {
        self.diagnostics.clone()
    }
}

fn resolve(host: &cpal::Host, selector: &DeviceSelector) -> Result<cpal::Device> {
    match selector {
        DeviceSelector::Default => host
            .default_input_device()
            .ok_or_else(|| Error::Audio("no default microphone found".into())),
        DeviceSelector::Id(id) => {
            let parsed: cpal::DeviceId = id
                .parse()
                .map_err(|e| cpal_error(&format!("invalid device id {id:?}"), e))?;
            host.device_by_id(&parsed)
                .ok_or_else(|| Error::Audio(format!("microphone {id:?} not found")))
        }
    }
}

enum Msg {
    Data {
        generation: u64,
        at: Instant,
        samples: Vec<f32>,
    },
    Error {
        generation: u64,
        error: cpal::Error,
    },
}

struct Opened {
    /// `None` once the stream died; dropped to release the device.
    stream: Option<cpal::Stream>,
    info: SourceInfo,
    rate: u32,
    channels: u16,
}

fn open(
    host: &cpal::Host,
    selector: &DeviceSelector,
    tx: &Sender<Msg>,
    generation: u64,
) -> Result<Opened> {
    let device = resolve(host, selector)?;
    let config = device
        .default_input_config()
        .map_err(|e| cpal_error("reading microphone format", e))?;
    let rate = config.sample_rate();
    let channels = config.channels();
    let format = config.sample_format();
    let stream_config: cpal::StreamConfig = config.into();
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, stream_config, tx, generation),
        SampleFormat::I16 => build::<i16>(&device, stream_config, tx, generation),
        SampleFormat::I32 => build::<i32>(&device, stream_config, tx, generation),
        SampleFormat::U16 => build::<u16>(&device, stream_config, tx, generation),
        SampleFormat::U8 => build::<u8>(&device, stream_config, tx, generation),
        SampleFormat::I8 => build::<i8>(&device, stream_config, tx, generation),
        SampleFormat::F64 => build::<f64>(&device, stream_config, tx, generation),
        other => Err(Error::Unsupported(format!(
            "microphone sample format {other}"
        ))),
    }?;
    stream
        .play()
        .map_err(|e| cpal_error("starting microphone", e))?;
    Ok(Opened {
        stream: Some(stream),
        info: SourceInfo {
            id: device_id(&device).unwrap_or_default(),
            name: device_name(&device),
            track: Track::Mic,
        },
        rate,
        channels,
    })
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    tx: &Sender<Msg>,
    generation: u64,
) -> Result<cpal::Stream>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let data_tx = tx.clone();
    let err_tx = tx.clone();
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                let at = Instant::now();
                let mut samples = Vec::with_capacity(data.len() / channels.max(1));
                downmix_into(data, channels, &mut samples);
                // Unbounded channel: never blocks the audio callback.
                let _ = data_tx.send(Msg::Data {
                    generation,
                    at,
                    samples,
                });
            },
            move |error| {
                let _ = err_tx.send(Msg::Error { generation, error });
            },
            None,
        )
        .map_err(|e| cpal_error("opening microphone", e))
}

/// Errors after which the stream delivers nothing more and must be reopened.
fn is_fatal(error: &cpal::Error) -> bool {
    use cpal::ErrorKind as K;
    matches!(
        error.kind(),
        K::DeviceNotAvailable | K::StreamInvalidated | K::DeviceChanged
    )
}

fn run(
    selector: DeviceSelector,
    sink: ChunkSink,
    diagnostics: Diagnostics,
    epoch: Instant,
    stop: Arc<AtomicBool>,
    ready: Ready,
) {
    let host = cpal::default_host();
    let (tx, rx) = mpsc::channel();
    let mut generation = 0;
    let opened = match open(&host, &selector, &tx, generation) {
        Ok(o) => o,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let mut processor =
        match TrackProcessor::new(Track::Mic, opened.rate, sink, diagnostics.clone()) {
            Ok(p) => p,
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
    diagnostics.update_stats(|s| s.native_channels = opened.channels);
    diagnostics.push(
        Track::Mic,
        CaptureEventKind::Started {
            device: opened.info.name.clone(),
        },
    );
    let _ = ready.send(Ok(opened.info.clone()));

    let mut current: Option<Opened> = Some(opened);
    let mut next_reopen: Option<Instant> = None;
    while !stop.load(Ordering::SeqCst) {
        pump(
            &rx,
            &mut processor,
            &diagnostics,
            &mut current,
            &mut next_reopen,
            generation,
            epoch,
        );

        if next_reopen.is_some_and(|t| Instant::now() >= t) {
            generation += 1;
            match open(&host, &selector, &tx, generation) {
                Ok(o) => {
                    let previous = current.take().map(|c| c.info.name);
                    if let Err(e) = processor.reopen(o.rate) {
                        diagnostics.push(
                            Track::Mic,
                            CaptureEventKind::Error {
                                message: e.to_string(),
                            },
                        );
                    }
                    diagnostics.update_stats(|s| s.native_channels = o.channels);
                    if let Some(from) = previous.filter(|from| *from != o.info.name) {
                        diagnostics.push(
                            Track::Mic,
                            CaptureEventKind::DefaultDeviceChanged {
                                from,
                                to: o.info.name.clone(),
                            },
                        );
                    }
                    diagnostics.push(
                        Track::Mic,
                        CaptureEventKind::Reopened {
                            device: o.info.name.clone(),
                        },
                    );
                    current = Some(o);
                    next_reopen = None;
                }
                Err(_) => next_reopen = Some(Instant::now() + REOPEN_EVERY),
            }
        }
    }
    drop(current);
    // Drain what the callback queued before the stream was dropped.
    while let Ok(Msg::Data {
        generation: g,
        at,
        samples,
    }) = rx.try_recv()
    {
        if g == generation {
            let _ = processor.push(at.duration_since(epoch).as_secs_f64(), &samples);
        }
    }
    if let Err(e) = processor.finish() {
        diagnostics.push(
            Track::Mic,
            CaptureEventKind::Error {
                message: e.to_string(),
            },
        );
    }
}

/// Waits for one message (or the poll timeout) and handles it.
fn pump(
    rx: &Receiver<Msg>,
    processor: &mut TrackProcessor,
    diagnostics: &Diagnostics,
    current: &mut Option<Opened>,
    next_reopen: &mut Option<Instant>,
    generation: u64,
    epoch: Instant,
) {
    let result = match rx.recv_timeout(POLL) {
        Ok(Msg::Data {
            generation: g,
            at,
            samples,
        }) if g == generation => processor.push(at.duration_since(epoch).as_secs_f64(), &samples),
        Ok(Msg::Data { .. }) => Ok(()), // stale block from a closed stream
        Ok(Msg::Error {
            generation: g,
            error,
        }) => {
            if g == generation && is_fatal(&error) && next_reopen.is_none() {
                diagnostics.push(
                    Track::Mic,
                    CaptureEventKind::DeviceLost {
                        reason: error.to_string(),
                    },
                );
                // Keep the old info for the "changed" event, drop the stream.
                if let Some(c) = current.as_mut() {
                    c.stream = None;
                }
                *next_reopen = Some(Instant::now());
            } else if g == generation {
                diagnostics.push(
                    Track::Mic,
                    CaptureEventKind::Error {
                        message: error.to_string(),
                    },
                );
            }
            Ok(())
        }
        Err(RecvTimeoutError::Timeout) => processor.idle(epoch.elapsed().as_secs_f64()),
        Err(RecvTimeoutError::Disconnected) => Ok(()),
    };
    if let Err(e) = result {
        diagnostics.push(
            Track::Mic,
            CaptureEventKind::Error {
                message: e.to_string(),
            },
        );
    }
}
