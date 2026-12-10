//! Recording side of « Une réunion »: the two sources of
//! `ta_audio::DualTrackRecorder`, pause, and the recordings folder.
//!
//! Pause: chunks are dropped while paused; the recorder fills the gap with
//! silence when the sound comes back, so both tracks keep the wall-clock
//! timeline (transcript times count from the start, pauses included).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ta_audio::{CaptureSource, DeviceSelector, Diagnostics, LoopbackSource, MicSource};
use ta_core::Result;
use ta_core::audio::{AudioSource, ChunkSink, SourceInfo, Track};

use crate::live::settings::{MicChoice, open_with_fallback};

/// Drops the chunks of `inner` while `paused` is set.
pub struct PausableSource {
    inner: Box<dyn CaptureSource>,
    paused: Arc<AtomicBool>,
}

impl PausableSource {
    pub fn new(inner: Box<dyn CaptureSource>, paused: Arc<AtomicBool>) -> Self {
        Self { inner, paused }
    }
}

impl AudioSource for PausableSource {
    fn info(&self) -> SourceInfo {
        self.inner.info()
    }

    fn start(&mut self, mut sink: ChunkSink) -> Result<()> {
        let paused = Arc::clone(&self.paused);
        self.inner.start(Box::new(move |chunk| {
            if !paused.load(Ordering::Relaxed) {
                sink(chunk);
            }
        }))
    }

    fn stop(&mut self) -> Result<()> {
        self.inner.stop()
    }
}

impl CaptureSource for PausableSource {
    fn diagnostics(&self) -> Diagnostics {
        self.inner.diagnostics()
    }
}

/// A source that delivers nothing: the recorder writes silence. Stands for
/// the system audio where it cannot be captured (not Windows, no output
/// device), so the microphone alone is recorded and transcribed.
pub struct SilentSource {
    track: Track,
    diagnostics: Diagnostics,
}

impl SilentSource {
    pub fn new(track: Track) -> Self {
        Self {
            track,
            diagnostics: Diagnostics::new(),
        }
    }
}

impl AudioSource for SilentSource {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "silence".into(),
            name: "Aucun".into(),
            track: self.track,
        }
    }

    fn start(&mut self, _sink: ChunkSink) -> Result<()> {
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        Ok(())
    }
}

impl CaptureSource for SilentSource {
    fn diagnostics(&self) -> Diagnostics {
        self.diagnostics.clone()
    }
}

/// The two opened sources of a meeting.
pub struct OpenedSources {
    pub mic: Box<dyn CaptureSource>,
    /// `None`: the system audio cannot be captured here.
    pub system: Option<Box<dyn CaptureSource>>,
    /// French notices (microphone fallback, no system audio).
    pub notices: Vec<String>,
}

/// Opens the capture devices (fakes in tests).
pub trait MeetingDevices: Send + Sync + 'static {
    fn open(&self, mic: Option<&MicChoice>) -> std::result::Result<OpenedSources, String>;
}

/// Notice when the system audio cannot be recorded.
pub fn no_system_notice(reason: &str) -> String {
    format!(
        "Le son de l'ordinateur (la voix des autres participants) ne peut pas être enregistré ici ({reason}) : seule votre voix, captée par le micro, sera transcrite."
    )
}

/// The sound card: microphone through cpal, system audio through WASAPI
/// loopback (Windows).
pub struct SoundCard;

impl MeetingDevices for SoundCard {
    fn open(&self, mic: Option<&MicChoice>) -> std::result::Result<OpenedSources, String> {
        let (mic, notice) = open_with_fallback(mic, |sel| MicSource::new(sel.clone()))?;
        let mut notices: Vec<String> = notice.into_iter().collect();
        let system: Option<Box<dyn CaptureSource>> =
            match LoopbackSource::new(DeviceSelector::Default) {
                Ok(s) => Some(Box::new(s)),
                Err(e) => {
                    eprintln!("meeting: no system audio: {e}");
                    let reason = if ta_audio::LOOPBACK_SUPPORTED {
                        "aucune sortie audio trouvée"
                    } else {
                        "possible seulement sous Windows pour l'instant"
                    };
                    notices.push(no_system_notice(reason));
                    None
                }
            };
        Ok(OpenedSources {
            mic: Box::new(mic),
            system,
            notices,
        })
    }
}

/// Elapsed recording time, pauses excluded.
#[derive(Debug, Clone)]
pub struct PauseClock {
    started: Instant,
    paused_total: Duration,
    paused_since: Option<Instant>,
}

impl PauseClock {
    pub fn start(now: Instant) -> Self {
        Self {
            started: now,
            paused_total: Duration::ZERO,
            paused_since: None,
        }
    }

    pub fn pause(&mut self, now: Instant) {
        self.paused_since.get_or_insert(now);
    }

    pub fn resume(&mut self, now: Instant) {
        if let Some(since) = self.paused_since.take() {
            self.paused_total += now.saturating_duration_since(since);
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused_since.is_some()
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        let end = self.paused_since.unwrap_or(now);
        end.saturating_duration_since(self.started)
            .saturating_sub(self.paused_total)
    }
}

/// A new folder under `root` named after `stamp` (`reunion-<stamp>`, then
/// `-2`, `-3`… if it exists): a recording never overwrites another one.
pub fn new_recording_dir(root: &Path, stamp: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(root)?;
    let safe: String = stamp
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    for n in 1..1000 {
        let name = if n == 1 {
            format!("reunion-{safe}")
        } else {
            format!("reunion-{safe}-{n}")
        };
        let dir = root.join(name);
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other(
        "too many recordings with the same name",
    ))
}
