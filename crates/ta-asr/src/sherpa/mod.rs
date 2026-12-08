//! sherpa-onnx engines (feature `sherpa`): Silero VAD, Parakeet TDT v3,
//! Nemotron 3.5 ASR Streaming, Qwen3-ASR.
//!
//! Linking: `sherpa-onnx-sys` downloads the prebuilt **static** libraries of
//! sherpa-onnx v2.0.3 (ONNX Runtime included, CPU only) from the sherpa-onnx
//! GitHub release at build time, or uses `SHERPA_ONNX_LIB_DIR` /
//! `SHERPA_ONNX_ARCHIVE_DIR`. On Windows the archive is built with the static
//! CRT (`/MT`). GPU (CUDA) needs the *shared* CUDA build of sherpa-onnx, see
//! `crates/ta-asr/README.md`.
//!
//! The VAD uses the safe `sherpa-onnx` wrapper. The recognizers call the C
//! API of `sherpa-onnx-sys` directly: the safe wrapper does not expose the
//! per-token log-probabilities that the anti-drift guard needs.

pub mod offline;
pub mod online;
pub mod vad;

use std::ffi::{CStr, CString, c_char};

use ta_core::placement::LaunchPlacement;
use ta_core::{Error, Result};

use crate::registry::EngineOptions;

/// ONNX Runtime execution provider for a placement. `cuda` only works with a
/// CUDA build of sherpa-onnx; the CPU build logs a warning and falls back to
/// the CPU.
pub(crate) fn provider(placement: &LaunchPlacement) -> &'static str {
    if placement.placement.uses_gpu() {
        "cuda"
    } else {
        "cpu"
    }
}

pub(crate) fn num_threads(options: &EngineOptions) -> i32 {
    let n = options.num_threads.unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(1, 8) as u32)
            .unwrap_or(2)
    });
    i32::try_from(n).unwrap_or(1)
}

/// Owns the C strings referenced by a config struct while it is in use.
#[derive(Default)]
pub(crate) struct CStrings(Vec<CString>);

impl CStrings {
    pub(crate) fn add(&mut self, s: &str) -> Result<*const c_char> {
        let c = CString::new(s).map_err(|_| Error::Inference(format!("NUL byte in `{s}`")))?;
        let p = c.as_ptr();
        self.0.push(c);
        Ok(p)
    }
}

/// Copies and frees a JSON string returned by the C API.
///
/// # Safety
/// `ptr` must be null or a string returned by a sherpa-onnx `...AsJson`
/// function, released with `free` after the copy.
pub(crate) unsafe fn take_json(
    ptr: *const c_char,
    free: unsafe extern "C" fn(*const c_char),
) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: non-null, NUL-terminated string owned by sherpa-onnx (caller contract).
    let s = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    // SAFETY: released exactly once with the matching destroy function.
    unsafe { free(ptr) };
    Some(s)
}

/// Version of the linked sherpa-onnx library.
pub fn version() -> String {
    // SAFETY: returns a static NUL-terminated string.
    unsafe { CStr::from_ptr(sherpa_onnx_sys::SherpaOnnxGetVersionStr()) }
        .to_string_lossy()
        .into_owned()
}
