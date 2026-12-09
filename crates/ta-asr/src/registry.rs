//! Engine registry: from a catalog id (`models/catalog.json`), a local model
//! folder and a [`LaunchPlacement`], builds the matching engine — or returns a
//! clear error when the engine is not compiled in this build or when model
//! files are missing.
//!
//! Model folder layout = the extracted upstream package (e.g. the sherpa-onnx
//! release archive). Files are looked up by role with a list of candidate
//! names, int8 first.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ta_core::asr::{AsrEngine, StreamingAsr};
use ta_core::lang::{Lang, LanguageProfile};
use ta_core::placement::LaunchPlacement;
use ta_core::vad::{Vad, VadConfig};
use ta_core::{Error, Result};

/// Inference runtime of an engine (and the Cargo feature that compiles it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineRuntime {
    /// sherpa-onnx + ONNX Runtime, feature `sherpa`.
    SherpaOnnx,
    /// moshi on candle, feature `kyutai`.
    Candle,
    /// whisper.cpp (ggml), feature `whisper`.
    WhisperCpp,
}

impl EngineRuntime {
    /// Cargo feature of `ta-asr` that compiles this runtime.
    pub fn feature(self) -> &'static str {
        match self {
            EngineRuntime::SherpaOnnx => "sherpa",
            EngineRuntime::Candle => "kyutai",
            EngineRuntime::WhisperCpp => "whisper",
        }
    }

    /// Whether this build contains the runtime.
    pub fn is_compiled(self) -> bool {
        match self {
            EngineRuntime::SherpaOnnx => cfg!(feature = "sherpa"),
            EngineRuntime::Candle => cfg!(feature = "kyutai"),
            EngineRuntime::WhisperCpp => cfg!(feature = "whisper"),
        }
    }
}

/// Whether this build runs Kyutai on NVIDIA GPUs: feature `kyutai` and
/// `RUSTFLAGS="--cfg ta_cuda"` (CUDA toolkit at build time). Without it a
/// GPU placement of Kyutai is refused (a CPU-only Kyutai is too slow for the
/// live dictation, doc 06 §4).
pub const KYUTAI_CUDA: bool = cfg!(all(feature = "kyutai", ta_cuda));

/// Whether this build runs Whisper (whisper.cpp) on NVIDIA GPUs: feature
/// `whisper` and `--cfg ta_cuda`. Without it a GPU placement of Whisper is
/// refused and the final pass stays on a CPU engine (doc 06 §2.7).
pub const WHISPER_CUDA: bool = cfg!(all(feature = "whisper", ta_cuda));

/// CUDA compute capability the GPU kernels of this build were compiled for
/// (`CUDA_COMPUTE_CAP` at build time, e.g. `86` → `(8, 6)`), when the build
/// has CUDA and the variable was set. candle compiles PTX for that single
/// architecture: it runs on GPUs of this capability or newer only, and its
/// bf16 kernels exist only when it is at least 8.0. The CI compiles the
/// whisper.cpp kernels for the same architecture (`CMAKE_CUDA_ARCHITECTURES`).
pub fn cuda_compute_cap() -> Option<(u32, u32)> {
    if !KYUTAI_CUDA && !WHISPER_CUDA {
        return None;
    }
    parse_compute_cap(option_env!("CUDA_COMPUTE_CAP")?)
}

/// Parses `CUDA_COMPUTE_CAP` (`86`, `8.6`, `120`).
pub fn parse_compute_cap(s: &str) -> Option<(u32, u32)> {
    let s = s.trim();
    if let Some((major, minor)) = s.split_once('.') {
        return Some((major.parse().ok()?, minor.parse().ok()?));
    }
    if s.len() < 2 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (major, minor) = s.split_at(s.len() - 1);
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// Implementation family inside a runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineFamily {
    SileroVad,
    /// Kyutai delayed-streams STT (moshi).
    Kyutai,
    /// NeMo cache-aware streaming transducer (Nemotron 3.5 ASR Streaming).
    NemoStreamingTransducer,
    /// NeMo offline transducer (Parakeet TDT).
    NemoTransducer,
    /// Qwen3-ASR (sherpa-onnx export: conv frontend + encoder + LLM decoder).
    Qwen3Asr,
    /// OpenAI Whisper, ggml file of whisper.cpp.
    Whisper,
}

/// One file (or folder) an engine needs, with accepted names in order of
/// preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileSpec {
    pub role: &'static str,
    pub candidates: &'static [&'static str],
    pub is_dir: bool,
    pub optional: bool,
}

const fn file(role: &'static str, candidates: &'static [&'static str]) -> FileSpec {
    FileSpec {
        role,
        candidates,
        is_dir: false,
        optional: false,
    }
}

/// Static description of a supported engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineSpec {
    /// Catalog id.
    pub id: &'static str,
    pub runtime: EngineRuntime,
    pub family: EngineFamily,
    pub batch: bool,
    pub streaming: bool,
    pub vad: bool,
    pub files: &'static [FileSpec],
    /// Where to get the files (shown in errors and in `asr_lab`).
    pub download_hint: &'static str,
}

const SHERPA_RELEASE: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/";

const TRANSDUCER_FILES: &[FileSpec] = &[
    file("encoder", &["encoder.int8.onnx", "encoder.onnx"]),
    file("decoder", &["decoder.int8.onnx", "decoder.onnx"]),
    file("joiner", &["joiner.int8.onnx", "joiner.onnx"]),
    file("tokens", &["tokens.txt"]),
];

/// Engines this crate knows, keyed by catalog id.
///
/// Not here (Dec 2026): `qwen3-asr-1.7b` (no sherpa-onnx export published;
/// an export with the same layout as the 0.6B would work with the
/// `Qwen3Asr` family), Canary (benchmarked, doc 06 §2.7).
pub const ENGINES: &[EngineSpec] = &[
    EngineSpec {
        id: "silero-vad-v6",
        runtime: EngineRuntime::SherpaOnnx,
        family: EngineFamily::SileroVad,
        batch: false,
        streaming: false,
        vad: true,
        files: &[file("model", &["silero_vad.onnx", "silero_vad_v6.onnx"])],
        download_hint: "https://raw.githubusercontent.com/snakers4/silero-vad/v6.3/src/silero_vad/data/silero_vad.onnx",
    },
    EngineSpec {
        id: "kyutai-stt-1b-en_fr",
        runtime: EngineRuntime::Candle,
        family: EngineFamily::Kyutai,
        batch: true,
        streaming: true,
        vad: false,
        files: &[
            FileSpec {
                role: "config",
                candidates: &["config.json"],
                is_dir: false,
                optional: true,
            },
            file(
                "model",
                &["model.safetensors", "model.q8.gguf", "model.gguf"],
            ),
            file("tokenizer", &["tokenizer_en_fr_audio_8000.model"]),
            file("mimi", &["mimi-pytorch-e351c8d8@125.safetensors"]),
        ],
        download_hint: "https://huggingface.co/kyutai/stt-1b-en_fr-candle (config.json, model.safetensors, tokenizer_en_fr_audio_8000.model, mimi-pytorch-e351c8d8@125.safetensors)",
    },
    EngineSpec {
        id: "nemotron-3.5-asr-streaming-0.6b",
        runtime: EngineRuntime::SherpaOnnx,
        family: EngineFamily::NemoStreamingTransducer,
        batch: false,
        streaming: true,
        vad: false,
        files: TRANSDUCER_FILES,
        download_hint: "sherpa-onnx release asr-models: sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-{160,560,1120}ms-int8-2026-06-11.tar.bz2",
    },
    EngineSpec {
        id: "parakeet-tdt-0.6b-v3",
        runtime: EngineRuntime::SherpaOnnx,
        family: EngineFamily::NemoTransducer,
        batch: true,
        streaming: false,
        vad: false,
        files: TRANSDUCER_FILES,
        download_hint: "sherpa-onnx release asr-models: sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2",
    },
    EngineSpec {
        id: "qwen3-asr-0.6b",
        runtime: EngineRuntime::SherpaOnnx,
        family: EngineFamily::Qwen3Asr,
        batch: true,
        streaming: false,
        vad: false,
        files: QWEN3_FILES,
        download_hint: "sherpa-onnx release asr-models: sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25.tar.bz2",
    },
    EngineSpec {
        id: "whisper-large-v3-turbo",
        runtime: EngineRuntime::WhisperCpp,
        family: EngineFamily::Whisper,
        batch: true,
        streaming: false,
        vad: false,
        // Quantised q5_0 first (what the catalog downloads: ~0.55 GB, about
        // 0.9 GB of VRAM with the CUDA buffers), then q8_0 and f16.
        files: &[file(
            "model",
            &[
                "ggml-large-v3-turbo-q5_0.bin",
                "ggml-large-v3-turbo-q8_0.bin",
                "ggml-large-v3-turbo.bin",
            ],
        )],
        download_hint: "https://huggingface.co/ggerganov/whisper.cpp (ggml-large-v3-turbo-q5_0.bin)",
    },
];

const QWEN3_FILES: &[FileSpec] = &[
    file(
        "conv_frontend",
        &["conv_frontend.int8.onnx", "conv_frontend.onnx"],
    ),
    file("encoder", &["encoder.int8.onnx", "encoder.onnx"]),
    file("decoder", &["decoder.int8.onnx", "decoder.onnx"]),
    FileSpec {
        role: "tokenizer",
        candidates: &["tokenizer"],
        is_dir: true,
        optional: false,
    },
];

/// Base URL of the sherpa-onnx model archives.
pub fn sherpa_release_url() -> &'static str {
    SHERPA_RELEASE
}

/// Looks an engine up by catalog id.
pub fn spec(id: &str) -> Option<&'static EngineSpec> {
    ENGINES.iter().find(|e| e.id == id)
}

/// Model files resolved in a model folder, by role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFiles {
    pub dir: PathBuf,
    files: Vec<(&'static str, PathBuf)>,
}

impl ModelFiles {
    /// Path of the file with `role`, if found.
    pub fn get(&self, role: &str) -> Option<&Path> {
        self.files
            .iter()
            .find(|(r, _)| *r == role)
            .map(|(_, p)| p.as_path())
    }

    /// Path of a mandatory file (resolution already checked its presence).
    pub fn require(&self, role: &str) -> Result<&Path> {
        self.get(role).ok_or_else(|| {
            Error::ModelUnavailable(format!("no `{role}` file in {}", self.dir.display()))
        })
    }

    /// UTF-8 path string for C APIs.
    pub fn require_str(&self, role: &str) -> Result<String> {
        let p = self.require(role)?;
        p.to_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::ModelUnavailable(format!("non UTF-8 path: {}", p.display())))
    }
}

/// Finds the files of `spec` in `dir`.
pub fn resolve_files(spec: &EngineSpec, dir: &Path) -> Result<ModelFiles> {
    if !dir.is_dir() {
        return Err(Error::ModelUnavailable(format!(
            "{}: model folder {} does not exist (download: {})",
            spec.id,
            dir.display(),
            spec.download_hint
        )));
    }
    let mut files = Vec::new();
    for f in spec.files {
        let found = f
            .candidates
            .iter()
            .map(|c| dir.join(c))
            .find(|p| if f.is_dir { p.is_dir() } else { p.is_file() });
        match found {
            Some(p) => files.push((f.role, p)),
            None if f.optional => {}
            None => {
                return Err(Error::ModelUnavailable(format!(
                    "{}: missing {} `{}` in {} (expected one of: {}; download: {})",
                    spec.id,
                    if f.is_dir { "folder" } else { "file" },
                    f.role,
                    dir.display(),
                    f.candidates.join(", "),
                    spec.download_hint
                )));
            }
        }
    }
    Ok(ModelFiles {
        dir: dir.to_path_buf(),
        files,
    })
}

/// Options common to all engines (not a `ta-core` contract).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineOptions {
    /// CPU threads (`None`: engine default).
    pub num_threads: Option<u32>,
    /// Lock the decoding language (`None`: automatic / bilingual).
    pub language: Option<Lang>,
    /// Soft hint for engines whose language prompt still lets other
    /// languages through verbatim (Qwen3-ASR): used when `language` is
    /// `None`. The mixed profile hints French: in automatic mode Qwen3-ASR
    /// 0.6B drifts to Chinese or translates into English on noisy,
    /// narrow-band audio (Bluetooth headset), while with the French prompt
    /// it keeps the English parts in English (doc 06 §2.1).
    #[serde(default)]
    pub language_hint: Option<Lang>,
    /// Kyutai weight dtype on GPU: `bf16` (default), `f16` or `f32`.
    pub dtype: Option<String>,
}

impl EngineOptions {
    /// Options for a language profile: monolingual profiles lock the language.
    pub fn for_profile(profile: &LanguageProfile) -> Self {
        Self {
            language: crate::guard::profile_lock(profile),
            language_hint: match profile {
                LanguageProfile::FrEnMixed => Some(Lang::Fr),
                _ => None,
            },
            ..Self::default()
        }
    }
}

/// What to build.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineRequest {
    pub model_id: String,
    pub model_dir: PathBuf,
    pub placement: LaunchPlacement,
    pub options: EngineOptions,
}

impl EngineRequest {
    pub fn new(model_id: impl Into<String>, model_dir: impl Into<PathBuf>) -> Self {
        Self {
            model_id: model_id.into(),
            model_dir: model_dir.into(),
            placement: LaunchPlacement::default(),
            options: EngineOptions::default(),
        }
    }
}

/// Engine factory.
#[derive(Debug, Clone, Copy, Default)]
pub struct EngineRegistry;

/// Capability asked for, used in error messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Capability {
    Batch,
    Streaming,
    Vad,
}

impl EngineRegistry {
    /// All engines known to this crate, compiled or not.
    pub fn engines(&self) -> &'static [EngineSpec] {
        ENGINES
    }

    /// Checks id, capability, compilation and files; returns the spec and files.
    fn prepare(
        &self,
        req: &EngineRequest,
        cap: Capability,
    ) -> Result<(&'static EngineSpec, ModelFiles)> {
        let spec = spec(&req.model_id).ok_or_else(|| {
            Error::Unsupported(format!(
                "unknown engine `{}` (known: {})",
                req.model_id,
                ENGINES.iter().map(|e| e.id).collect::<Vec<_>>().join(", ")
            ))
        })?;
        let ok = match cap {
            Capability::Batch => spec.batch,
            Capability::Streaming => spec.streaming,
            Capability::Vad => spec.vad,
        };
        if !ok {
            return Err(Error::Unsupported(format!(
                "engine `{}` has no {cap:?} mode",
                spec.id
            )));
        }
        if !spec.runtime.is_compiled() {
            return Err(Error::Unsupported(format!(
                "engine `{}` is not compiled in this build (cargo feature `{}` of ta-asr)",
                spec.id,
                spec.runtime.feature()
            )));
        }
        let files = resolve_files(spec, &req.model_dir)?;
        Ok((spec, files))
    }

    /// Builds a batch engine (pass 2, files).
    pub fn create_batch(&self, req: &EngineRequest) -> Result<Box<dyn AsrEngine>> {
        let (spec, files) = self.prepare(req, Capability::Batch)?;
        build_batch(spec, &files, req)
    }

    /// Builds a streaming engine (pass 1); one instance per live stream.
    pub fn create_streaming(&self, req: &EngineRequest) -> Result<Box<dyn StreamingAsr>> {
        let (spec, files) = self.prepare(req, Capability::Streaming)?;
        build_streaming(spec, &files, req)
    }

    /// Builds a VAD.
    pub fn create_vad(&self, req: &EngineRequest, config: VadConfig) -> Result<Box<dyn Vad>> {
        let (spec, files) = self.prepare(req, Capability::Vad)?;
        build_vad(spec, &files, req, config)
    }
}

#[allow(unused_variables)]
fn build_batch(
    spec: &EngineSpec,
    files: &ModelFiles,
    req: &EngineRequest,
) -> Result<Box<dyn AsrEngine>> {
    match spec.family {
        #[cfg(feature = "sherpa")]
        EngineFamily::NemoTransducer | EngineFamily::Qwen3Asr => Ok(Box::new(
            crate::sherpa::offline::SherpaOfflineAsr::new(spec, files, req)?,
        )),
        #[cfg(feature = "kyutai")]
        EngineFamily::Kyutai => Ok(Box::new(crate::kyutai::KyutaiBatch::new(spec, files, req)?)),
        #[cfg(feature = "whisper")]
        EngineFamily::Whisper => Ok(Box::new(crate::whisper::WhisperBatch::new(
            spec, files, req,
        )?)),
        _ => Err(not_compiled(spec)),
    }
}

#[allow(unused_variables)]
fn build_streaming(
    spec: &EngineSpec,
    files: &ModelFiles,
    req: &EngineRequest,
) -> Result<Box<dyn StreamingAsr>> {
    match spec.family {
        #[cfg(feature = "sherpa")]
        EngineFamily::NemoStreamingTransducer => Ok(Box::new(
            crate::sherpa::online::SherpaStreamingAsr::new(spec, files, req)?,
        )),
        #[cfg(feature = "kyutai")]
        EngineFamily::Kyutai => Ok(Box::new(crate::kyutai::KyutaiStreaming::new(
            spec, files, req,
        )?)),
        _ => Err(not_compiled(spec)),
    }
}

#[allow(unused_variables)]
fn build_vad(
    spec: &EngineSpec,
    files: &ModelFiles,
    req: &EngineRequest,
    config: VadConfig,
) -> Result<Box<dyn Vad>> {
    match spec.family {
        #[cfg(feature = "sherpa")]
        EngineFamily::SileroVad => Ok(Box::new(crate::sherpa::vad::SileroVad::new(
            files,
            req,
            config,
            crate::sherpa::vad::SileroOptions::default(),
        )?)),
        _ => Err(not_compiled(spec)),
    }
}

fn not_compiled(spec: &EngineSpec) -> Error {
    Error::Unsupported(format!(
        "engine `{}` is not compiled in this build (cargo feature `{}` of ta-asr)",
        spec.id,
        spec.runtime.feature()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ta-asr-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn every_engine_is_in_the_catalog() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/catalog.json");
        let catalog: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        let models = catalog["models"].as_array().unwrap();
        for e in ENGINES {
            let entry = models
                .iter()
                .find(|m| m["id"] == e.id)
                .unwrap_or_else(|| panic!("{} missing from models/catalog.json", e.id));
            let kind = entry["kind"].as_str().unwrap();
            assert_eq!(e.vad, kind == "vad", "{}", e.id);
            if kind == "asr_streaming" {
                assert!(e.streaming, "{}", e.id);
            }
            let runtime = entry["runtime"].as_str().unwrap();
            let expected = match e.runtime {
                EngineRuntime::SherpaOnnx => "sherpa_onnx",
                EngineRuntime::Candle => "candle",
                EngineRuntime::WhisperCpp => "whisper_cpp",
            };
            assert_eq!(runtime, expected, "runtime of {} in the catalog", e.id);
            // Plain files downloaded one by one (Hugging Face repos, e.g.
            // Kyutai): the catalog must fetch every file the engine needs,
            // under a name it looks for, and nothing else.
            if entry["source"]["hf_repo"].is_string() {
                let paths: Vec<&str> = entry["source"]["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| f["path"].as_str().unwrap())
                    .collect();
                for f in e.files.iter().filter(|f| !f.optional) {
                    assert!(
                        f.candidates.iter().any(|c| paths.contains(c)),
                        "{}: catalog lacks the `{}` file ({:?})",
                        e.id,
                        f.role,
                        f.candidates
                    );
                }
                for p in &paths {
                    assert!(
                        e.files.iter().any(|f| f.candidates.contains(p)),
                        "{}: catalog file {p} is not used by the engine",
                        e.id
                    );
                }
            }
        }
    }

    #[test]
    fn unknown_engine_and_wrong_mode() {
        let reg = EngineRegistry;
        let err = reg
            .create_batch(&EngineRequest::new("whisper-large-v3", "/nowhere"))
            .err()
            .unwrap();
        assert!(
            matches!(err, Error::Unsupported(ref m) if m.contains("unknown engine")),
            "{err}"
        );
        let err = reg
            .create_streaming(&EngineRequest::new("parakeet-tdt-0.6b-v3", "/nowhere"))
            .err()
            .unwrap();
        assert!(
            matches!(err, Error::Unsupported(ref m) if m.contains("no Streaming mode")),
            "{err}"
        );
    }

    #[test]
    fn missing_model_or_feature_is_explicit() {
        let reg = EngineRegistry;
        let dir = tmp_dir("empty");
        let err = reg
            .create_batch(&EngineRequest::new("parakeet-tdt-0.6b-v3", &dir))
            .err()
            .unwrap();
        if cfg!(feature = "sherpa") {
            assert!(
                matches!(err, Error::ModelUnavailable(ref m) if m.contains("missing file `encoder`")),
                "{err}"
            );
        } else {
            assert!(
                matches!(err, Error::Unsupported(ref m) if m.contains("not compiled") && m.contains("`sherpa`")),
                "{err}"
            );
        }
        let err = reg
            .create_streaming(&EngineRequest::new(
                "kyutai-stt-1b-en_fr",
                dir.join("absent"),
            ))
            .err()
            .unwrap();
        if cfg!(feature = "kyutai") {
            assert!(
                matches!(err, Error::ModelUnavailable(ref m) if m.contains("does not exist")),
                "{err}"
            );
        } else {
            assert!(
                matches!(err, Error::Unsupported(ref m) if m.contains("`kyutai`")),
                "{err}"
            );
        }
        let err = reg
            .create_batch(&EngineRequest::new("whisper-large-v3-turbo", &dir))
            .err()
            .unwrap();
        if cfg!(feature = "whisper") {
            assert!(
                matches!(err, Error::ModelUnavailable(ref m) if m.contains("ggml-large-v3-turbo-q5_0.bin")),
                "{err}"
            );
        } else {
            assert!(
                matches!(err, Error::Unsupported(ref m) if m.contains("`whisper`")),
                "{err}"
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn whisper_prefers_the_quantised_model() {
        let dir = tmp_dir("whisper");
        let spec = spec("whisper-large-v3-turbo").unwrap();
        assert!(spec.batch && !spec.streaming);
        fs::write(dir.join("ggml-large-v3-turbo.bin"), b"x").unwrap();
        let files = resolve_files(spec, &dir).unwrap();
        assert_eq!(
            files.get("model").unwrap(),
            dir.join("ggml-large-v3-turbo.bin")
        );
        fs::write(dir.join("ggml-large-v3-turbo-q5_0.bin"), b"x").unwrap();
        let files = resolve_files(spec, &dir).unwrap();
        assert_eq!(
            files.get("model").unwrap(),
            dir.join("ggml-large-v3-turbo-q5_0.bin")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn resolves_preferred_candidates() {
        let dir = tmp_dir("qwen");
        for f in [
            "encoder.onnx",
            "encoder.int8.onnx",
            "decoder.onnx",
            "conv_frontend.onnx",
        ] {
            fs::write(dir.join(f), b"x").unwrap();
        }
        let spec = spec("qwen3-asr-0.6b").unwrap();
        let err = resolve_files(spec, &dir).unwrap_err();
        assert!(err.to_string().contains("folder `tokenizer`"), "{err}");
        fs::create_dir(dir.join("tokenizer")).unwrap();
        let files = resolve_files(spec, &dir).unwrap();
        assert_eq!(files.get("encoder").unwrap(), dir.join("encoder.int8.onnx"));
        assert_eq!(files.get("decoder").unwrap(), dir.join("decoder.onnx"));
        assert!(
            files
                .require_str("tokenizer")
                .unwrap()
                .ends_with("tokenizer")
        );
        // Optional files may be absent.
        let k = spec_files_without_optional("kyutai-stt-1b-en_fr");
        assert_eq!(k, ["model", "tokenizer", "mimi"]);
        fs::remove_dir_all(dir).unwrap();
    }

    fn spec_files_without_optional(id: &str) -> Vec<&'static str> {
        spec(id)
            .unwrap()
            .files
            .iter()
            .filter(|f| !f.optional)
            .map(|f| f.role)
            .collect()
    }

    #[test]
    fn compute_capability_of_the_build() {
        assert_eq!(parse_compute_cap("86"), Some((8, 6)));
        assert_eq!(parse_compute_cap("75"), Some((7, 5)));
        assert_eq!(parse_compute_cap("120"), Some((12, 0)));
        assert_eq!(parse_compute_cap("8.9"), Some((8, 9)));
        assert_eq!(parse_compute_cap("8"), None);
        assert_eq!(parse_compute_cap("sm_86"), None);
        if !KYUTAI_CUDA && !WHISPER_CUDA {
            assert_eq!(cuda_compute_cap(), None);
        }
    }

    #[test]
    fn options_follow_the_profile() {
        assert_eq!(
            EngineOptions::for_profile(&LanguageProfile::French).language,
            Some(Lang::Fr)
        );
        assert_eq!(
            EngineOptions::for_profile(&LanguageProfile::FrEnMixed).language,
            None
        );
        assert_eq!(
            EngineOptions::for_profile(&LanguageProfile::FrEnMixed).language_hint,
            Some(Lang::Fr)
        );
        assert_eq!(
            EngineOptions::for_profile(&LanguageProfile::English).language_hint,
            None
        );
    }
}
