//! Whether the live dictation can run Kyutai stt-1b-en_fr on the NVIDIA GPU
//! (pass 1 of the mixed profile, doc 06 §2.1), and Whisper large-v3-turbo
//! (final pass 2, doc 06 §2.7).
//!
//! Each has its own verdict ([`GpuVerdicts`]): Whisper needs less memory
//! than Kyutai, and one failing on the GPU does not take the other down.
//!
//! Only the GPU build of the app can: feature `asr-kyutai` and
//! `RUSTFLAGS="--cfg ta_cuda"` ([`ta_asr::registry::KYUTAI_CUDA`]). A
//! CPU-only Kyutai is too slow for the live dictation (doc 06 §4), so every
//! other build keeps Nemotron (CPU) and says why.
//!
//! Two checks:
//! 1. a cheap one, before loading ([`verdict`]): build, NVIDIA GPU seen by
//!    NVML, its compute capability against the one the CUDA kernels were
//!    compiled for, its memory; it also picks the weight dtype (bf16 from
//!    compute capability 8.0, f16 below);
//! 2. the real one, while loading: CUDA device initialisation and a warm-up
//!    of Kyutai on the GPU. A failure there is remembered for the rest of the
//!    process ([`LiveGpu::record_failure`]) so the models planned and the
//!    models loaded stay the same (Nemotron), with the reason.
//!
//! Nothing here touches the network.

use std::sync::{Mutex, OnceLock};

use ta_models::{Backend, ComputeCapability, GpuVendor, HardwareInfo};

/// Smallest total VRAM worth trying Kyutai on: ≈ 2 GB of bf16/f16 weights,
/// ≈ 0.4 GB of Mimi codec (f32), the CUDA context and activations. A card
/// that turns out too small fails the warm-up and falls back cleanly.
pub const KYUTAI_MIN_VRAM_MB: u64 = 3_584;

/// Smallest total VRAM worth trying Whisper turbo q5_0 on: ≈ 0.55 GB of
/// weights, ≈ 0.3 GB of CUDA buffers (beam search 5) and the CUDA context.
pub const WHISPER_MIN_VRAM_MB: u64 = 2_048;

/// What this build can do on a GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildGpu {
    /// Kyutai compiled with CUDA (the GPU build of the app).
    pub cuda: bool,
    /// Whisper (whisper.cpp) compiled with CUDA (the GPU build of the app).
    pub whisper_cuda: bool,
    /// Compute capability the CUDA kernels were compiled for, when known.
    pub compute_cap: Option<ComputeCapability>,
}

impl BuildGpu {
    /// This binary.
    pub fn current() -> Self {
        Self {
            cuda: ta_asr::registry::KYUTAI_CUDA,
            whisper_cuda: ta_asr::registry::WHISPER_CUDA,
            compute_cap: ta_asr::registry::cuda_compute_cap()
                .map(|(major, minor)| ComputeCapability::new(major, minor)),
        }
    }
}

/// The NVIDIA GPU CUDA would use, as seen by NVML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NvidiaGpu {
    pub name: String,
    pub compute_capability: Option<ComputeCapability>,
    pub vram_total_mb: u64,
}

/// Can live pass 1 run Kyutai on the GPU?
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuLive {
    /// Yes, on `gpu` with weights in `dtype` (`bf16` or `f16`).
    Usable { gpu: String, dtype: &'static str },
    /// No; French reason shown next to the stand-in model.
    Unusable(String),
}

impl GpuLive {
    pub fn is_usable(&self) -> bool {
        matches!(self, GpuLive::Usable { .. })
    }
}

/// GPU verdicts of the two speech models that can run on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuVerdicts {
    /// Kyutai, live pass 1.
    pub live: GpuLive,
    /// Whisper, final pass 2.
    pub final_pass: GpuLive,
    /// This build has the CUDA Whisper: when it cannot use the GPU, the
    /// stand-in final pass says why (not worth saying in CPU builds).
    pub final_gpu_build: bool,
}

/// Only the live verdict is known (callers that never use the GPU for the
/// final pass, e.g. file import): Whisper stays off the GPU.
impl From<&GpuLive> for GpuVerdicts {
    fn from(live: &GpuLive) -> Self {
        Self {
            live: live.clone(),
            final_pass: GpuLive::Unusable(FINAL_PASS_ON_CPU.into()),
            final_gpu_build: false,
        }
    }
}

impl From<&GpuVerdicts> for GpuVerdicts {
    fn from(v: &GpuVerdicts) -> Self {
        v.clone()
    }
}

/// Reason given by builds without CUDA.
pub const NO_GPU_BUILD: &str = "version sans carte graphique : Kyutai demande la version « carte graphique (NVIDIA) » de l'application";

/// Reason given for Whisper where only the CPU engines are used (file
/// import, which has no GPU verdict of its own yet).
pub const FINAL_PASS_ON_CPU: &str =
    "la transcription de fichiers utilise pour l'instant les modèles du processeur";

/// Reason given for Whisper by builds without its CUDA kernels.
pub const NO_WHISPER_GPU_BUILD: &str = "version sans carte graphique : Whisper demande la version « carte graphique (NVIDIA) » de l'application";

fn unusable(detail: impl std::fmt::Display) -> GpuLive {
    GpuLive::Unusable(format!("carte graphique non utilisable : {detail}"))
}

/// The cheap check (no CUDA call): see the module documentation.
pub fn verdict(build: &BuildGpu, gpu: Option<&NvidiaGpu>) -> GpuLive {
    if !build.cuda {
        return GpuLive::Unusable(NO_GPU_BUILD.into());
    }
    let gpu = match supported_gpu(build, gpu) {
        Ok(gpu) => gpu,
        Err(v) => return v,
    };
    if gpu.vram_total_mb < KYUTAI_MIN_VRAM_MB {
        return unusable(format!(
            "« {} » n'a que {:.1} Go de mémoire, Kyutai en demande environ {:.1}",
            gpu.name,
            gpu.vram_total_mb as f64 / 1024.0,
            KYUTAI_MIN_VRAM_MB as f64 / 1024.0
        ));
    }
    // bf16 needs the GPU (Ampere, CC 8.0+) and kernels compiled for 8.0+
    // (candle only builds its bf16 kernels for those architectures).
    let bf16 = gpu
        .compute_capability
        .is_some_and(ComputeCapability::supports_bf16)
        && build.compute_cap.is_none_or(|b| b.supports_bf16());
    GpuLive::Usable {
        gpu: gpu.name.clone(),
        dtype: if bf16 { "bf16" } else { "f16" },
    }
}

/// The cheap check for Whisper (final pass): same build and GPU checks as
/// [`verdict`], with Whisper's smaller memory floor. The weights are q5_0
/// whatever the GPU (`dtype`).
pub fn final_verdict(build: &BuildGpu, gpu: Option<&NvidiaGpu>) -> GpuLive {
    if !build.whisper_cuda {
        return GpuLive::Unusable(NO_WHISPER_GPU_BUILD.into());
    }
    let gpu = match supported_gpu(build, gpu) {
        Ok(gpu) => gpu,
        Err(v) => return v,
    };
    if gpu.vram_total_mb < WHISPER_MIN_VRAM_MB {
        return unusable(format!(
            "« {} » n'a que {:.1} Go de mémoire, Whisper en demande environ {:.1}",
            gpu.name,
            gpu.vram_total_mb as f64 / 1024.0,
            WHISPER_MIN_VRAM_MB as f64 / 1024.0
        ));
    }
    GpuLive::Usable {
        gpu: gpu.name.clone(),
        dtype: "q5_0",
    }
}

/// An NVIDIA GPU whose generation the CUDA kernels of this build support.
fn supported_gpu<'a>(
    build: &BuildGpu,
    gpu: Option<&'a NvidiaGpu>,
) -> Result<&'a NvidiaGpu, GpuLive> {
    let Some(gpu) = gpu else {
        return Err(unusable(
            "aucune carte NVIDIA détectée (pilote NVIDIA absent ?)",
        ));
    };
    let Some(cc) = gpu.compute_capability else {
        return Err(unusable(format!(
            "génération de « {} » illisible (pilote NVIDIA trop ancien ?)",
            gpu.name
        )));
    };
    if let Some(min) = build.compute_cap
        && cc < min
    {
        return Err(unusable(format!(
            "« {} » (compute capability {}) est plus ancienne que ce que gère cette version (compute capability {} ou plus)",
            gpu.name,
            cc.label(),
            min.label()
        )));
    }
    Ok(gpu)
}

/// French reason for a Kyutai load or warm-up failure on the GPU.
pub fn failure_reason(e: &ta_core::Error) -> String {
    model_failure_reason(e, "Kyutai")
}

/// French reason for a load or warm-up failure of `model` on the GPU.
pub fn model_failure_reason(e: &ta_core::Error, model: &str) -> String {
    let m = e.to_string();
    let detail = if m.contains("OUT_OF_MEMORY") || m.contains("out of memory") {
        "mémoire de la carte graphique insuffisante (fermez les jeux et logiciels qui l'utilisent, puis redémarrez l'application)".to_owned()
    } else if m.contains("UNSUPPORTED_PTX_VERSION") {
        "pilote NVIDIA trop ancien pour cette version : mettez-le à jour (pilote 560 ou plus récent), puis redémarrez l'application".to_owned()
    } else if m.contains("NO_BINARY_FOR_GPU")
        || m.contains("INVALID_PTX")
        || m.contains("INVALID_IMAGE")
    {
        "cette carte est trop ancienne pour cette version de l'application".to_owned()
    } else if matches!(
        e,
        ta_core::Error::ModelUnavailable(_) | ta_core::Error::Io(_)
    ) {
        format!(
            "fichiers du modèle {model} illisibles, retéléchargez-le depuis l'écran « Modèles » ({m})"
        )
    } else {
        m
    };
    format!("carte graphique non utilisable : {detail}")
}

/// Finds the NVIDIA GPU of the machine (injected in tests).
pub trait GpuProbe: Send + Sync + 'static {
    fn nvidia_gpu(&self) -> Option<NvidiaGpu>;
}

/// The real machine, through `ta-models` (DXGI + NVML on Windows, NVML on
/// Linux). CUDA device 0 is assumed to be the first NVIDIA card with CUDA.
pub struct SystemProbe;

impl GpuProbe for SystemProbe {
    fn nvidia_gpu(&self) -> Option<NvidiaGpu> {
        HardwareInfo::detect(None)
            .gpus
            .into_iter()
            .find(|g| g.vendor == GpuVendor::Nvidia && g.backends.contains(&Backend::Cuda))
            .map(|g| NvidiaGpu {
                name: g.name,
                compute_capability: g.compute_capability,
                vram_total_mb: g.vram_total_mb,
            })
    }
}

/// GPU state of the live dictation, shared by the engine loader and the
/// `live_models` command.
pub struct LiveGpu {
    build: BuildGpu,
    probe: Box<dyn GpuProbe>,
    probed: OnceLock<Option<NvidiaGpu>>,
    checked: OnceLock<GpuLive>,
    failure: Mutex<Option<String>>,
    final_checked: OnceLock<GpuLive>,
    final_failure: Mutex<Option<String>>,
}

impl LiveGpu {
    pub fn new(build: BuildGpu, probe: impl GpuProbe) -> Self {
        Self {
            build,
            probe: Box::new(probe),
            probed: OnceLock::new(),
            checked: OnceLock::new(),
            failure: Mutex::new(None),
            final_checked: OnceLock::new(),
            final_failure: Mutex::new(None),
        }
    }

    /// This binary on this machine.
    pub fn system() -> Self {
        Self::new(BuildGpu::current(), SystemProbe)
    }

    pub fn build(&self) -> BuildGpu {
        self.build
    }

    /// Current verdict: the first load failure if any, else the cheap check
    /// (run once; the probe is only called by GPU builds).
    pub fn status(&self) -> GpuLive {
        if let Some(reason) = self
            .failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return GpuLive::Unusable(reason);
        }
        self.checked
            .get_or_init(|| verdict(&self.build, self.gpu()))
            .clone()
    }

    /// The NVIDIA GPU, probed once and only by GPU builds.
    fn gpu(&self) -> Option<&NvidiaGpu> {
        self.probed
            .get_or_init(|| {
                (self.build.cuda || self.build.whisper_cuda)
                    .then(|| self.probe.nvidia_gpu())
                    .flatten()
            })
            .as_ref()
    }

    /// Verdict of Whisper (final pass), like [`LiveGpu::status`].
    pub fn final_status(&self) -> GpuLive {
        if let Some(reason) = self
            .final_failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return GpuLive::Unusable(reason);
        }
        self.final_checked
            .get_or_init(|| final_verdict(&self.build, self.gpu()))
            .clone()
    }

    /// Both verdicts.
    pub fn verdicts(&self) -> GpuVerdicts {
        GpuVerdicts {
            live: self.status(),
            final_pass: self.final_status(),
            final_gpu_build: self.build.whisper_cuda,
        }
    }

    /// Whisper failed on the GPU: CPU final pass for the rest of the process.
    pub fn record_final_failure(&self, reason: String) {
        let mut failure = self.final_failure.lock().unwrap_or_else(|e| e.into_inner());
        failure.get_or_insert(reason);
    }

    /// Kyutai failed on the GPU: Nemotron (CPU) for the rest of the process.
    pub fn record_failure(&self, reason: String) {
        let mut failure = self.failure.lock().unwrap_or_else(|e| e.into_inner());
        failure.get_or_insert(reason);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub(crate) const GPU_BUILD: BuildGpu = BuildGpu {
        cuda: true,
        whisper_cuda: true,
        compute_cap: Some(ComputeCapability::new(8, 6)),
    };

    pub(crate) fn rtx(cc: (u32, u32), vram_mb: u64) -> NvidiaGpu {
        NvidiaGpu {
            name: "NVIDIA GeForce RTX test".into(),
            compute_capability: Some(ComputeCapability::new(cc.0, cc.1)),
            vram_total_mb: vram_mb,
        }
    }

    /// Fixed answer, counting the calls.
    pub(crate) struct FakeProbe(pub Option<NvidiaGpu>, pub Arc<AtomicUsize>);

    impl GpuProbe for FakeProbe {
        fn nvidia_gpu(&self) -> Option<NvidiaGpu> {
            self.1.fetch_add(1, Ordering::SeqCst);
            self.0.clone()
        }
    }

    pub(crate) fn fake(build: BuildGpu, gpu: Option<NvidiaGpu>) -> LiveGpu {
        LiveGpu::new(build, FakeProbe(gpu, Arc::default()))
    }

    fn reason(v: GpuLive) -> String {
        match v {
            GpuLive::Unusable(r) => r,
            usable => panic!("expected unusable, got {usable:?}"),
        }
    }

    #[test]
    fn cpu_build_never_uses_the_gpu() {
        let cpu = BuildGpu {
            cuda: false,
            whisper_cuda: false,
            compute_cap: None,
        };
        let r = reason(verdict(&cpu, Some(&rtx((8, 9), 8192))));
        assert!(r.starts_with("version sans carte graphique"), "{r}");
    }

    #[test]
    fn dtype_follows_the_compute_capability() {
        for (cc, dtype) in [((8, 6), "bf16"), ((8, 9), "bf16"), ((12, 0), "bf16")] {
            assert_eq!(
                verdict(&GPU_BUILD, Some(&rtx(cc, 8192))),
                GpuLive::Usable {
                    gpu: "NVIDIA GeForce RTX test".into(),
                    dtype
                },
                "{cc:?}"
            );
        }
        // A build for Turing (7.5): f16 everywhere, even on Ampere cards,
        // since its PTX has no bf16 kernels.
        let turing = BuildGpu {
            cuda: true,
            whisper_cuda: true,
            compute_cap: Some(ComputeCapability::new(7, 5)),
        };
        for cc in [(7, 5), (8, 6)] {
            assert!(
                matches!(
                    verdict(&turing, Some(&rtx(cc, 6144))),
                    GpuLive::Usable { dtype: "f16", .. }
                ),
                "{cc:?}"
            );
        }
        // Unknown build target (local build): the GPU decides.
        let local = BuildGpu {
            cuda: true,
            whisper_cuda: true,
            compute_cap: None,
        };
        assert!(matches!(
            verdict(&local, Some(&rtx((7, 5), 6144))),
            GpuLive::Usable { dtype: "f16", .. }
        ));
        assert!(matches!(
            verdict(&local, Some(&rtx((8, 6), 6144))),
            GpuLive::Usable { dtype: "bf16", .. }
        ));
    }

    #[test]
    fn unusable_gpus_say_why() {
        let r = reason(verdict(&GPU_BUILD, None));
        assert!(r.contains("aucune carte NVIDIA"), "{r}");
        // PTX compiled for 8.6 does not run on older GPUs.
        let r = reason(verdict(&GPU_BUILD, Some(&rtx((7, 5), 6144))));
        assert!(
            r.contains("compute capability 7.5") && r.contains("8.6"),
            "{r}"
        );
        let r = reason(verdict(&GPU_BUILD, Some(&rtx((8, 0), 40_000))));
        assert!(r.contains("8.0"), "{r}");
        let r = reason(verdict(&GPU_BUILD, Some(&rtx((8, 6), 2048))));
        assert!(r.contains("2.0 Go"), "{r}");
        let mut unknown = rtx((8, 6), 8192);
        unknown.compute_capability = None;
        let r = reason(verdict(&GPU_BUILD, Some(&unknown)));
        assert!(r.contains("illisible"), "{r}");
    }

    #[test]
    fn probe_runs_once_and_failures_stick() {
        let calls = Arc::new(AtomicUsize::new(0));
        let gpu = LiveGpu::new(
            GPU_BUILD,
            FakeProbe(Some(rtx((8, 6), 8192)), Arc::clone(&calls)),
        );
        assert!(gpu.status().is_usable());
        assert!(gpu.status().is_usable());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        gpu.record_failure("carte graphique non utilisable : premier".into());
        gpu.record_failure("second".into());
        assert_eq!(
            gpu.status(),
            GpuLive::Unusable("carte graphique non utilisable : premier".into())
        );

        // CPU builds do not even probe.
        let calls = Arc::new(AtomicUsize::new(0));
        let cpu = LiveGpu::new(
            BuildGpu {
                cuda: false,
                whisper_cuda: false,
                compute_cap: None,
            },
            FakeProbe(Some(rtx((8, 6), 8192)), Arc::clone(&calls)),
        );
        assert!(!cpu.status().is_usable());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn whisper_has_its_own_verdict() {
        // A 3 GB card: too small for Kyutai, enough for Whisper q5_0.
        let small = rtx((8, 6), 3072);
        assert!(!verdict(&GPU_BUILD, Some(&small)).is_usable());
        assert_eq!(
            final_verdict(&GPU_BUILD, Some(&small)),
            GpuLive::Usable {
                gpu: "NVIDIA GeForce RTX test".into(),
                dtype: "q5_0"
            }
        );
        let r = reason(final_verdict(&GPU_BUILD, Some(&rtx((8, 6), 1024))));
        assert!(r.contains("Whisper en demande environ 2.0"), "{r}");
        let r = reason(final_verdict(&GPU_BUILD, Some(&rtx((7, 5), 8192))));
        assert!(r.contains("compute capability 7.5"), "{r}");
        let r = reason(final_verdict(&GPU_BUILD, None));
        assert!(r.contains("aucune carte NVIDIA"), "{r}");
        // A build with CUDA Kyutai only.
        let kyutai_only = BuildGpu {
            whisper_cuda: false,
            ..GPU_BUILD
        };
        let r = reason(final_verdict(&kyutai_only, Some(&rtx((8, 6), 8192))));
        assert_eq!(r, NO_WHISPER_GPU_BUILD);
    }

    #[test]
    fn final_failures_do_not_touch_kyutai() {
        let calls = Arc::new(AtomicUsize::new(0));
        let gpu = LiveGpu::new(
            GPU_BUILD,
            FakeProbe(Some(rtx((8, 6), 6144)), Arc::clone(&calls)),
        );
        let v = gpu.verdicts();
        assert!(v.live.is_usable() && v.final_pass.is_usable() && v.final_gpu_build);
        gpu.record_final_failure("carte graphique non utilisable : mémoire".into());
        let v = gpu.verdicts();
        assert!(v.live.is_usable());
        assert_eq!(
            v.final_pass,
            GpuLive::Unusable("carte graphique non utilisable : mémoire".into())
        );
        // One probe for both verdicts.
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Callers with the live verdict only never put Whisper on the GPU.
        let v = GpuVerdicts::from(&gpu.status());
        assert!(!v.final_pass.is_usable() && !v.final_gpu_build);
    }

    #[test]
    fn failure_reasons_are_french_and_specific() {
        let oom = ta_core::Error::Inference(
            "kyutai: DriverError(CUDA_ERROR_OUT_OF_MEMORY, \"out of memory\")".into(),
        );
        assert!(failure_reason(&oom).contains("mémoire de la carte graphique insuffisante"));
        let ptx = ta_core::Error::Inference(
            "kyutai: DriverError(CUDA_ERROR_UNSUPPORTED_PTX_VERSION, \"…\")".into(),
        );
        assert!(failure_reason(&ptx).contains("pilote NVIDIA trop ancien"));
        let old = ta_core::Error::Inference("CUDA_ERROR_NO_BINARY_FOR_GPU".into());
        assert!(failure_reason(&old).contains("trop ancienne"));
        let files = ta_core::Error::ModelUnavailable("bad header".into());
        assert!(failure_reason(&files).contains("retéléchargez"));
        let other = ta_core::Error::Unsupported("kyutai: CUDA device 0 unavailable: x".into());
        let r = failure_reason(&other);
        assert!(
            r.starts_with("carte graphique non utilisable : ") && r.contains("CUDA device 0"),
            "{r}"
        );
    }
}
