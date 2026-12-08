//! System audio capture ("what the others say").
//!
//! - **Windows**: WASAPI loopback on a render endpoint (the default output
//!   device unless a device id is given), through the `wasapi` crate.
//! - **macOS / Linux**: not implemented yet, [`LoopbackSource::new`] returns
//!   [`Error::Unsupported`] (Core Audio process taps and PipeWire come later).

use ta_core::audio::{AudioSource, ChunkSink, SourceInfo};
use ta_core::{Error, Result};

use crate::CaptureSource;
use crate::devices::DeviceSelector;
use crate::diagnostics::Diagnostics;

/// Captures the system output as [`ta_core::audio::Track::System`], mono, 16 kHz.
///
/// WASAPI loopback delivers nothing while nothing plays: the source then
/// emits silence in real time, so the track stays aligned with the
/// microphone. When following the default device, a change of default
/// output (headset plugged in…) reopens the stream on the new device; the
/// switch is reported in [`Diagnostics`] and the hole is filled with silence.
pub struct LoopbackSource {
    #[cfg_attr(not(windows), allow(dead_code))]
    selector: DeviceSelector,
    info: SourceInfo,
    diagnostics: Diagnostics,
    #[cfg(windows)]
    worker: Option<crate::worker::Worker>,
}

impl LoopbackSource {
    /// Prepares a loopback source on an output device.
    pub fn new(selector: DeviceSelector) -> Result<Self> {
        #[cfg(windows)]
        {
            let info = windows_impl::probe(&selector)?;
            Ok(Self {
                selector,
                info,
                diagnostics: Diagnostics::new(),
                worker: None,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = selector;
            Err(unsupported())
        }
    }
}

#[cfg(not(windows))]
fn unsupported() -> Error {
    Error::Unsupported(format!(
        "system audio capture is not implemented on {} yet (Windows only)",
        std::env::consts::OS
    ))
}

impl AudioSource for LoopbackSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    fn start(&mut self, sink: ChunkSink) -> Result<()> {
        #[cfg(windows)]
        {
            if self.worker.is_some() {
                return Err(Error::Audio("system audio already started".into()));
            }
            let selector = self.selector.clone();
            let diagnostics = self.diagnostics.clone();
            let epoch = std::time::Instant::now();
            let (worker, info) =
                crate::worker::Worker::spawn("ta-audio-loopback", move |stop, ready| {
                    windows_impl::run(selector, sink, diagnostics, epoch, stop, ready);
                })?;
            self.info = info;
            self.worker = Some(worker);
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = sink;
            Err(unsupported())
        }
    }

    fn stop(&mut self) -> Result<()> {
        #[cfg(windows)]
        if let Some(mut worker) = self.worker.take() {
            worker.stop();
        }
        Ok(())
    }
}

impl CaptureSource for LoopbackSource {
    fn diagnostics(&self) -> Diagnostics {
        self.diagnostics.clone()
    }
}

/// Strips the cpal host prefix (`wasapi:`) from a device id from
/// [`crate::list_devices`], giving the WASAPI endpoint id.
#[cfg_attr(not(windows), allow(dead_code))]
fn endpoint_id(id: &str) -> &str {
    id.strip_prefix("wasapi:").unwrap_or(id)
}

#[cfg(windows)]
mod windows_impl {
    use std::collections::VecDeque;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use ta_core::audio::{ChunkSink, SourceInfo, Track};
    use ta_core::{Error, Result};
    use wasapi::{
        AudioCaptureClient, AudioClient, DeviceEnumerator, Direction, SampleType, StreamMode,
        WaveFormat,
    };

    use super::endpoint_id;
    use crate::convert::downmix_f32_le_bytes_into;
    use crate::devices::DeviceSelector;
    use crate::diagnostics::{CaptureEventKind, Diagnostics};
    use crate::processor::TrackProcessor;
    use crate::worker::Ready;

    /// Polling period of the capture loop (the shared-mode engine period is
    /// 10 ms).
    const POLL: Duration = Duration::from_millis(10);
    /// WASAPI buffer: 1 s, so a stalled thread does not lose audio.
    const BUFFER_HNS: i64 = 10_000_000;
    /// How often the default output device is checked.
    const DEFAULT_CHECK_EVERY: Duration = Duration::from_millis(500);
    const REOPEN_EVERY: Duration = Duration::from_secs(1);

    fn err(context: &str, e: impl std::fmt::Display) -> Error {
        Error::Audio(format!("{context}: {e}"))
    }

    fn com_init() {
        // A fresh thread: MTA initialisation cannot conflict.
        let _ = wasapi::initialize_mta().ok();
    }

    fn device(selector: &DeviceSelector) -> Result<wasapi::Device> {
        let enumerator = DeviceEnumerator::new().map_err(|e| err("device enumerator", e))?;
        let device = match selector {
            DeviceSelector::Default => enumerator
                .get_default_device(Direction::Render)
                .map_err(|e| err("no default output device", e))?,
            DeviceSelector::Id(id) => enumerator
                .get_device(endpoint_id(id))
                .map_err(|e| err(&format!("output device {id:?} not found"), e))?,
        };
        if device.get_direction() != Direction::Render {
            return Err(Error::Audio(
                "system audio needs an output device (speakers/headset), not a microphone".into(),
            ));
        }
        Ok(device)
    }

    fn info_of(device: &wasapi::Device) -> SourceInfo {
        SourceInfo {
            id: device
                .get_id()
                .map(|id| format!("wasapi:{id}"))
                .unwrap_or_default(),
            name: device
                .get_friendlyname()
                .unwrap_or_else(|_| "unknown output".into()),
            track: Track::System,
        }
    }

    /// Resolves the device on a short-lived helper thread, so COM is never
    /// initialised on the caller's thread (which may be an STA UI thread).
    pub(super) fn probe(selector: &DeviceSelector) -> Result<SourceInfo> {
        let selector = selector.clone();
        thread::spawn(move || {
            com_init();
            device(&selector).map(|d| info_of(&d))
        })
        .join()
        .map_err(|_| Error::Audio("device probe panicked".into()))?
    }

    struct Stream {
        client: AudioClient,
        capture: AudioCaptureClient,
        info: SourceInfo,
        endpoint: String,
        rate: u32,
        channels: usize,
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            let _ = self.client.stop_stream();
        }
    }

    fn open(selector: &DeviceSelector) -> Result<Stream> {
        let device = device(selector)?;
        let info = info_of(&device);
        let endpoint = device.get_id().unwrap_or_default();
        let mut client = device
            .get_iaudioclient()
            .map_err(|e| err("audio client", e))?;
        let mix = client.get_mixformat().map_err(|e| err("mix format", e))?;
        let rate = mix.get_samplespersec();
        let channels = usize::from(mix.get_nchannels());
        // Float at the engine's own rate and layout: autoconvert only changes
        // the sample type, never resamples.
        let format = WaveFormat::new(32, 32, SampleType::Float, rate as usize, channels, None);
        let mode = StreamMode::PollingShared {
            autoconvert: true,
            buffer_duration_hns: BUFFER_HNS,
        };
        // Capture direction on a render device = loopback.
        client
            .initialize_client(&format, Direction::Capture, mode, None)
            .map_err(|e| err("initialising loopback", e))?;
        let capture = client
            .get_audiocaptureclient()
            .map_err(|e| err("capture client", e))?;
        client
            .start_stream()
            .map_err(|e| err("starting loopback", e))?;
        Ok(Stream {
            client,
            capture,
            info,
            endpoint,
            rate,
            channels,
        })
    }

    fn default_endpoint() -> Option<String> {
        DeviceEnumerator::new()
            .ok()?
            .get_default_device(Direction::Render)
            .ok()?
            .get_id()
            .ok()
    }

    /// Appends every pending packet to `bytes`; an error means the device is
    /// gone (unplugged, disabled, format changed).
    fn read_all(
        stream: &Stream,
        bytes: &mut VecDeque<u8>,
        diagnostics: &Diagnostics,
    ) -> std::result::Result<(), wasapi::WasapiError> {
        while let Some(frames) = stream.capture.get_next_packet_size()? {
            if frames == 0 {
                break;
            }
            let info = stream.capture.read_from_device_to_deque(bytes)?;
            if info.flags.data_discontinuity {
                diagnostics.push(Track::System, CaptureEventKind::Discontinuity);
            }
        }
        Ok(())
    }

    pub(super) fn run(
        selector: DeviceSelector,
        sink: ChunkSink,
        diagnostics: Diagnostics,
        epoch: Instant,
        stop: Arc<AtomicBool>,
        ready: Ready,
    ) {
        com_init();
        let stream = match open(&selector) {
            Ok(s) => s,
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
        let mut processor =
            match TrackProcessor::new(Track::System, stream.rate, sink, diagnostics.clone()) {
                Ok(p) => p,
                Err(e) => {
                    let _ = ready.send(Err(e));
                    return;
                }
            };
        let channels = stream.channels;
        diagnostics.update_stats(|s| s.native_channels = channels as u16);
        diagnostics.push(
            Track::System,
            CaptureEventKind::Started {
                device: stream.info.name.clone(),
            },
        );
        let _ = ready.send(Ok(stream.info.clone()));

        let follow_default = selector == DeviceSelector::Default;
        let mut current = Some(stream);
        let mut last_name = current
            .as_ref()
            .map(|s| s.info.name.clone())
            .unwrap_or_default();
        let mut bytes: VecDeque<u8> = VecDeque::new();
        let mut mono: Vec<f32> = Vec::new();
        let mut next_default_check = Instant::now() + DEFAULT_CHECK_EVERY;
        let mut next_reopen: Option<Instant> = None;
        let mut reopen_failures = 0_u32;
        let report = |e: Error| {
            diagnostics.push(
                Track::System,
                CaptureEventKind::Error {
                    message: e.to_string(),
                },
            )
        };

        while !stop.load(Ordering::SeqCst) {
            let mut lost = None;
            bytes.clear();
            if let Some(stream) = current.as_ref() {
                if let Err(e) = read_all(stream, &mut bytes, &diagnostics) {
                    lost = Some(e.to_string());
                }
                if !bytes.is_empty() {
                    let now = epoch.elapsed().as_secs_f64();
                    mono.clear();
                    downmix_f32_le_bytes_into(bytes.make_contiguous(), stream.channels, &mut mono);
                    if let Err(e) = processor.push(now, &mono) {
                        report(e);
                    }
                }
            }
            // Nothing played (or no device): keep the track advancing.
            if bytes.is_empty()
                && let Err(e) = processor.idle(epoch.elapsed().as_secs_f64())
            {
                report(e);
            }

            if let Some(reason) = lost {
                diagnostics.push(Track::System, CaptureEventKind::DeviceLost { reason });
                current = None;
                next_reopen = Some(Instant::now());
            }

            // Default output changed (headset plugged in, user switched).
            if follow_default && current.is_some() && Instant::now() >= next_default_check {
                next_default_check = Instant::now() + DEFAULT_CHECK_EVERY;
                let open_endpoint = current.as_ref().map(|s| s.endpoint.as_str());
                if let Some(new) = default_endpoint()
                    && Some(new.as_str()) != open_endpoint
                {
                    current = None;
                    next_reopen = Some(Instant::now());
                }
            }

            if next_reopen.is_some_and(|t| Instant::now() >= t) {
                match open(&selector) {
                    Ok(stream) => {
                        if let Err(e) = processor.reopen(stream.rate) {
                            report(e);
                        }
                        let ch = stream.channels as u16;
                        diagnostics.update_stats(|s| s.native_channels = ch);
                        if stream.info.name != last_name {
                            diagnostics.push(
                                Track::System,
                                CaptureEventKind::DefaultDeviceChanged {
                                    from: last_name.clone(),
                                    to: stream.info.name.clone(),
                                },
                            );
                        }
                        diagnostics.push(
                            Track::System,
                            CaptureEventKind::Reopened {
                                device: stream.info.name.clone(),
                            },
                        );
                        last_name = stream.info.name.clone();
                        current = Some(stream);
                        next_reopen = None;
                        reopen_failures = 0;
                    }
                    Err(e) => {
                        // Report the first failure only: retries run every second.
                        if reopen_failures == 0 {
                            report(e);
                        }
                        reopen_failures += 1;
                        next_reopen = Some(Instant::now() + REOPEN_EVERY);
                    }
                }
            }
            thread::sleep(POLL);
        }
        drop(current);
        if let Err(e) = processor.finish() {
            report(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_id_strips_host_prefix() {
        assert_eq!(
            endpoint_id("wasapi:{0.0.0.00000000}.{abc}"),
            "{0.0.0.00000000}.{abc}"
        );
        assert_eq!(
            endpoint_id("{0.0.0.00000000}.{abc}"),
            "{0.0.0.00000000}.{abc}"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn unsupported_outside_windows() {
        assert!(matches!(
            LoopbackSource::new(DeviceSelector::Default),
            Err(Error::Unsupported(_))
        ));
    }
}
