//! Microphone and system audio capture (spike S2, base of lot 4.1).
//!
//! - [`MicSource`]: microphone through cpal, any OS.
//! - [`LoopbackSource`]: system audio through WASAPI loopback (Windows only
//!   for now; [`ta_core::Error::Unsupported`] elsewhere).
//! - [`DualTrackRecorder`]: records both into `mic.wav` + `system.wav` +
//!   `manifest.json`, aligned on one timeline, crash-resistant.
//! - [`list_devices`]: inputs and outputs for the UI.
//!
//! Every source delivers mono `f32` chunks at
//! [`ta_core::audio::ENGINE_SAMPLE_RATE`] whose `t0` counts seconds since the
//! source was started. Sources keep their timeline on the wall clock (silence
//! fill, clock drift correction, see [`timeline`]).

pub mod analysis;
pub mod convert;
pub mod devices;
pub mod diagnostics;
pub mod loopback;
pub mod mic;
pub mod processor;
pub mod recorder;
pub mod resample;
pub mod timeline;
mod worker;

pub use devices::{DeviceInfo, DeviceSelector, LOOPBACK_SUPPORTED, list_devices};
pub use diagnostics::{CaptureEvent, CaptureEventKind, Diagnostics, TrackStats};
pub use loopback::LoopbackSource;
pub use mic::MicSource;
pub use recorder::{DualTrackRecorder, Manifest, RecorderConfig, RecorderStatus};

use ta_core::Result;
use ta_core::audio::{AudioSource, ChunkSink, SourceInfo};

/// An [`AudioSource`] that also reports capture events and statistics
/// (device changes, silence fill, clock correction).
///
/// Local extension of the `ta-core` contract, which has no side channel for
/// these yet.
pub trait CaptureSource: AudioSource {
    fn diagnostics(&self) -> Diagnostics;
}

/// Adapts any [`AudioSource`] (file decoder, test fake…) to
/// [`CaptureSource`], with empty diagnostics.
pub struct PlainSource<S> {
    inner: S,
    diagnostics: Diagnostics,
}

impl<S: AudioSource> PlainSource<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            diagnostics: Diagnostics::new(),
        }
    }
}

impl<S: AudioSource> AudioSource for PlainSource<S> {
    fn info(&self) -> SourceInfo {
        self.inner.info()
    }

    fn start(&mut self, sink: ChunkSink) -> Result<()> {
        self.inner.start(sink)
    }

    fn stop(&mut self) -> Result<()> {
        self.inner.stop()
    }
}

impl<S: AudioSource> CaptureSource for PlainSource<S> {
    fn diagnostics(&self) -> Diagnostics {
        self.diagnostics.clone()
    }
}
