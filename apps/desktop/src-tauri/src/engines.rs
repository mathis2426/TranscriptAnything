//! Engines of the live dictation: which models a language profile needs,
//! where their files are, and loading them once so every dictation reuses
//! them.
//!
//! The models come from the configuration chosen on the « Modèles » screen
//! (`model-config.json`, see [`crate::lab`]) when there is one for the
//! profile, else from the catalog defaults ([`pick_models`]). They live in
//! [`crate::models::models_dir`]`/<catalog id>/`. Nothing is ever
//! downloaded here: a missing model is a clear error that names it.
//!
//! Every model runs on the CPU (sherpa-onnx), except in the GPU build of the
//! app, on an NVIDIA GPU that passes [`crate::gpu`]'s checks: Kyutai
//! stt-1b-en_fr for live pass 1 of the mixed profile, and Whisper
//! large-v3-turbo (whisper.cpp) for the final pass 2 of every live profile
//! (doc 06 §2.7). Otherwise Nemotron and Qwen3-ASR 0.6B / Parakeet (CPU)
//! stand in for them and [`ModelPick::reason`] says why.
//!
//! The cleaning LLM (pass 3b) is optional: the `cleaning` model of the
//! chosen configuration, run by llama-server ([`crate::llm`]) with the
//! placement of the calibration. When it or the llama.cpp runtime is not
//! downloaded, or does not start, the dictation keeps the rules only and
//! [`crate::llm::CleaningStatus`] says why.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use ta_asr::registry::{self, EngineOptions, EngineRegistry, EngineRequest};
use ta_core::asr::{AsrEngine, EngineInfo, Hypothesis, StreamingAsr};
use ta_core::audio::ENGINE_SAMPLE_RATE;
use ta_core::lang::LanguageProfile;
use ta_core::placement::{LaunchPlacement, Placement};
use ta_core::vad::{Vad, VadConfig};
use ta_models::{Catalog, ModelEntry, Role, Runtime};
use ta_pipeline::{Cleaner, LiveEngines};

use crate::gpu::{self, GpuLive, GpuVerdicts, LiveGpu};
use crate::lab::{ChosenConfiguration, MODEL_CONFIG_FILE};
use crate::llm::{CleaningEngine, CleaningLaunch, CleaningStatus};

/// Role of a model in the live pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Vad,
    LivePass1,
    FinalPass2,
    /// Optional cleaning LLM (GGUF).
    Cleaning,
    /// Optional llama-server runtime of the cleaning LLM.
    LlmRuntime,
}

impl ModelRole {
    /// Matching catalog role.
    fn catalog_role(self) -> Role {
        match self {
            ModelRole::Vad => Role::Vad,
            ModelRole::LivePass1 => Role::LivePass1,
            ModelRole::FinalPass2 => Role::FinalPass2,
            ModelRole::Cleaning | ModelRole::LlmRuntime => Role::Cleaning,
        }
    }

    /// Role name in `model-config.json` (`ta_models::PlanRole`); the VAD is
    /// not part of the calibrated plan.
    fn plan_role(self) -> Option<&'static str> {
        match self {
            ModelRole::Vad => None,
            ModelRole::LivePass1 => Some("live_stt"),
            ModelRole::FinalPass2 => Some("final_stt"),
            ModelRole::Cleaning => Some("cleaning"),
            ModelRole::LlmRuntime => None,
        }
    }

    /// Whether the `ta-asr` engine can play this role.
    fn fits(self, spec: &registry::EngineSpec) -> bool {
        match self {
            ModelRole::Vad => spec.vad,
            ModelRole::LivePass1 => spec.streaming,
            ModelRole::FinalPass2 => spec.batch,
            ModelRole::Cleaning | ModelRole::LlmRuntime => false,
        }
    }

    /// Whether the live dictation of this build can load `entry` for this
    /// role under `profile`: a sherpa-onnx model (the CPU runtime compiled
    /// into the app), a candle model (Kyutai) for live pass 1 when its GPU
    /// verdict is usable (Kyutai is only real-time on a GPU, doc 06), or a
    /// whisper.cpp model (Whisper) for the final pass when its GPU verdict
    /// is usable (only the GPU build has the CUDA Whisper), that `ta-asr` can
    /// build for the role. transcribe.cpp is not integrated yet.
    fn can_load(self, entry: &ModelEntry, profile: &LanguageProfile, gpu: &GpuVerdicts) -> bool {
        let runtime = match entry.runtime {
            Some(Runtime::SherpaOnnx) => true,
            Some(Runtime::Candle) => self == ModelRole::LivePass1 && gpu.live.is_usable(),
            Some(Runtime::WhisperCpp) => {
                self == ModelRole::FinalPass2 && gpu.final_pass.is_usable()
            }
            _ => false,
        };
        runtime
            && entry.roles.contains(&self.catalog_role())
            && entry.serves_profile(profile)
            && registry::spec(&entry.id).is_some_and(|s| self.fits(s))
    }
}

/// A model chosen for a role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelPick {
    pub role: ModelRole,
    /// Catalog id, also the folder name under the models root.
    pub model_id: String,
    /// Display name from the catalog.
    pub name: String,
    /// Name of the model of the chosen configuration that this one replaces
    /// because the live dictation cannot load it yet (e.g. Kyutai or
    /// Qwen3-ASR 1.7B); `None` when the chosen model is used as is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    /// Why [`ModelPick::replaces`] could not be used, in French, when this
    /// build knows a specific reason (no GPU build, unusable GPU…).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// GPU the model runs on, with the weight type of Kyutai (« NVIDIA
    /// GeForce RTX 3060 · bf16 »); `None`: the processor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu: Option<String>,
}

impl ModelPick {
    fn of(role: ModelRole, entry: &ModelEntry, gpu: &GpuVerdicts) -> Self {
        let on_gpu = match (entry.runtime, &gpu.live, &gpu.final_pass) {
            (Some(Runtime::Candle), GpuLive::Usable { gpu, dtype }, _) => {
                Some(format!("{gpu} · {dtype}"))
            }
            (Some(Runtime::WhisperCpp), _, GpuLive::Usable { gpu, .. }) => Some(gpu.clone()),
            _ => None,
        };
        ModelPick {
            role,
            model_id: entry.id.clone(),
            name: entry.name.clone(),
            replaces: None,
            reason: None,
            gpu: on_gpu,
        }
    }
}

/// The optional cleaning LLM of a live session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleaningPick {
    pub model: ModelPick,
    /// Placement planned by the calibration (CPU without a plan); `Err`:
    /// the calibration says it does not fit (French reason).
    pub placement: Result<LaunchPlacement, String>,
    /// The model and the llama.cpp runtime are on disk. Filled by the
    /// loader: engines loaded without them are reloaded once they appear.
    pub on_disk: bool,
}

/// The three models of a live session, plus the optional cleaning LLM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveModels {
    pub vad: ModelPick,
    pub streaming: ModelPick,
    pub batch: ModelPick,
    pub cleaning: Option<CleaningPick>,
}

impl LiveModels {
    /// The required models (speech).
    pub fn all(&self) -> [&ModelPick; 3] {
        [&self.vad, &self.streaming, &self.batch]
    }
}

/// Cleaning model `entry` with `placement`.
fn cleaning_pick(entry: &ModelEntry, placement: Result<LaunchPlacement, String>) -> CleaningPick {
    let variant = crate::llm::runtime_variant();
    let on_gpu = placement.as_ref().ok().filter(|p| {
        variant.is_some_and(ta_llm::runtime::RuntimeVariant::has_gpu_backend)
            && matches!(p.placement, Placement::Gpu | Placement::Hybrid { .. })
    });
    CleaningPick {
        model: ModelPick {
            role: ModelRole::Cleaning,
            model_id: entry.id.clone(),
            name: entry.name.clone(),
            replaces: None,
            reason: None,
            // Shown as « Sur la carte graphique (…) ».
            gpu: on_gpu.map(|p| match p.placement {
                Placement::Hybrid { gpu_layers } => {
                    format!("{gpu_layers} couches, le reste en mémoire vive")
                }
                _ => "toutes les couches".into(),
            }),
        },
        placement,
        on_disk: false,
    }
}

/// The ModelPick of the llama.cpp runtime.
fn runtime_pick(entry: &ModelEntry) -> ModelPick {
    ModelPick {
        role: ModelRole::LlmRuntime,
        model_id: entry.id.clone(),
        name: entry.name.clone(),
        replaces: None,
        reason: None,
        gpu: None,
    }
}

/// French label of a profile, for messages.
pub fn profile_label(profile: &LanguageProfile) -> &'static str {
    match profile {
        LanguageProfile::FrEnMixed => "Français + anglais mélangés",
        LanguageProfile::French => "Français",
        LanguageProfile::English => "Anglais",
        LanguageProfile::Other { .. } => "Autre langue",
    }
}

fn catalog() -> Result<&'static Catalog, String> {
    crate::models::catalog().map_err(|e| format!("Catalogue des modèles illisible : {}", e.message))
}

fn live_check(profile: &LanguageProfile) -> Result<(), String> {
    if profile.supports_live() {
        Ok(())
    } else {
        Err(format!(
            "Le profil « {} » n'a pas de dictée en direct : choisissez Français, Anglais ou Français + anglais mélangés.",
            profile_label(profile)
        ))
    }
}

/// Default models of the live pipeline for `profile`, from the catalog.
///
/// For each role, the candidates are the non-rejected catalog entries that
/// list the role and the profile and that this build can load
/// ([`ModelRole::can_load`]); `default` entries win over `candidate` ones.
/// With the current catalog: Silero VAD + Nemotron 3.5 Streaming for every
/// live profile (Kyutai for the mixed profile when its GPU verdict is
/// usable), then Whisper large-v3-turbo on the GPU when its verdict is
/// usable, else Parakeet TDT v3 for French and English and Qwen3-ASR 0.6B
/// for the mixed profile (Parakeet translates mixed French/English into
/// English, doc 06 §1.1, so the catalog does not list it for `fr_en_mixed`;
/// Qwen3-ASR 1.7B is not sherpa-onnx). In the GPU build, a CPU final pass
/// standing in for Whisper names it, with the reason.
pub fn pick_models(
    profile: &LanguageProfile,
    gpu: impl Into<GpuVerdicts>,
) -> Result<LiveModels, String> {
    let gpu = &gpu.into();
    live_check(profile)?;
    let catalog = catalog()?;
    let pick = |role: ModelRole| -> Result<ModelPick, String> {
        catalog
            .for_profile(profile, role.catalog_role())
            .into_iter()
            .find(|m| role.can_load(m, profile, gpu))
            .map(|m| ModelPick::of(role, m, gpu))
            .ok_or_else(|| {
                format!(
                    "Aucun modèle du catalogue ne peut tenir le rôle « {:?} » pour le profil « {} ».",
                    role.catalog_role(),
                    profile_label(profile)
                )
            })
    };
    let mut batch = pick(ModelRole::FinalPass2)?;
    if let (true, GpuLive::Unusable(reason)) = (gpu.final_gpu_build, &gpu.final_pass) {
        let whisper = catalog
            .for_profile(profile, Role::FinalPass2)
            .into_iter()
            .find(|m| m.runtime == Some(Runtime::WhisperCpp) && registry::spec(&m.id).is_some());
        if let Some(whisper) = whisper.filter(|w| w.id != batch.model_id) {
            batch.replaces = Some(whisper.name.clone());
            batch.reason = Some(reason.clone());
        }
    }
    Ok(LiveModels {
        vad: pick(ModelRole::Vad)?,
        streaming: pick(ModelRole::LivePass1)?,
        batch,
        // Without a calibration: the smallest cleaning model, on the CPU.
        cleaning: crate::llm::default_cleaning_model(catalog, profile)
            .map(|e| cleaning_pick(e, Ok(LaunchPlacement::default()))),
    })
}

/// Models of the live pipeline for `profile`, honouring the configuration
/// chosen on the « Modèles » screen.
///
/// `chosen` applies only when it was made for the same profile (its models
/// are calibrated per profile). Its `live_stt` and `final_stt` models are
/// used when this build can load them; otherwise the catalog default of the
/// role is used and [`ModelPick::replaces`] names the chosen model, so the
/// UI can say so (with [`ModelPick::reason`] when the GPU is the cause).
/// The VAD is always the catalog default. The `cleaning` model is used with
/// the live-phase placement of the calibration when it is a llama.cpp model.
pub fn plan_models(
    profile: &LanguageProfile,
    chosen: Option<&ChosenConfiguration>,
    gpu: impl Into<GpuVerdicts>,
) -> Result<LiveModels, String> {
    let gpu = &gpu.into();
    let defaults = pick_models(profile, gpu)?;
    let Some(chosen) = chosen.filter(|c| &c.profile == profile) else {
        return Ok(defaults);
    };
    let catalog = catalog()?;
    let apply = |default: ModelPick| -> ModelPick {
        let wanted = default
            .role
            .plan_role()
            .and_then(|role| chosen.models.iter().find(|m| m.role == role));
        let Some(wanted) = wanted else {
            return default;
        };
        match catalog.get(&wanted.model_id) {
            Some(entry) if default.role.can_load(entry, profile, gpu) => {
                ModelPick::of(default.role, entry, gpu)
            }
            entry => {
                let reason = match (entry.and_then(|e| e.runtime), default.role) {
                    (Some(Runtime::Candle), ModelRole::LivePass1) => match &gpu.live {
                        GpuLive::Unusable(reason) => Some(reason.clone()),
                        GpuLive::Usable { .. } => None,
                    },
                    (Some(Runtime::WhisperCpp), ModelRole::FinalPass2) => match &gpu.final_pass {
                        GpuLive::Unusable(reason) => Some(reason.clone()),
                        GpuLive::Usable { .. } => None,
                    },
                    _ => None,
                };
                let name = entry
                    .map(|e| e.name.clone())
                    .or_else(|| (!wanted.model_name.is_empty()).then(|| wanted.model_name.clone()))
                    .unwrap_or_else(|| wanted.model_id.clone());
                ModelPick {
                    replaces: Some(name),
                    reason,
                    ..default
                }
            }
        }
    };
    let cleaning = chosen
        .models
        .iter()
        .find(|m| m.role == "cleaning")
        .and_then(|m| catalog.get(&m.model_id))
        .filter(|e| e.runtime == Some(Runtime::LlamaCpp))
        .map(|entry| {
            let placement = crate::llm::planned_placement(&chosen.configuration, &entry.id)
                .map(Option::unwrap_or_default);
            cleaning_pick(entry, placement)
        })
        .or(defaults.cleaning);
    Ok(LiveModels {
        vad: defaults.vad,
        streaming: apply(defaults.streaming),
        batch: apply(defaults.batch),
        cleaning,
    })
}

/// Reads `model-config.json` from the application config directory
/// (`None` when absent or unreadable: the catalog defaults apply).
pub fn read_chosen(config_dir: Option<&Path>) -> Option<ChosenConfiguration> {
    crate::lab::read_json(&config_dir?.join(MODEL_CONFIG_FILE))
}

fn missing_message(pick: &ModelPick, dir: &Path, detail: &str) -> String {
    format!(
        "Le modèle « {} » ({}) est introuvable{detail} dans {}. Téléchargez-le depuis l'écran « Modèles ».",
        pick.name,
        pick.model_id,
        dir.display()
    )
}

/// How deep [`locate`] looks under `<root>/<id>/`: the downloader keeps the
/// upstream paths (Silero lands in `src/silero_vad/data/`) and an archive
/// extracted in place keeps its top-level folder.
const LOCATE_DEPTH: usize = 4;

/// First folder at most `depth` levels under `dir` (itself included) that
/// holds the files of `spec`. Hidden folders are skipped.
fn find_files(spec: &registry::EngineSpec, dir: &Path, depth: usize) -> Option<PathBuf> {
    if registry::resolve_files(spec, dir).is_ok() {
        return Some(dir.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subdirs.sort();
    subdirs
        .iter()
        .find_map(|sub| find_files(spec, sub, depth - 1))
}

/// Finds the folder holding the files of `pick` under `<root>/<id>/` (that
/// folder or one of its sub-folders, see [`LOCATE_DEPTH`]).
pub fn locate(root: &Path, pick: &ModelPick) -> Result<PathBuf, String> {
    let spec = registry::spec(&pick.model_id)
        .ok_or_else(|| format!("Modèle inconnu du moteur : {}", pick.model_id))?;
    let dir = root.join(&pick.model_id);
    if !dir.is_dir() {
        return Err(missing_message(pick, &dir, ""));
    }
    if let Some(found) = find_files(spec, &dir, LOCATE_DEPTH) {
        return Ok(found);
    }
    let mut archives = false;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            archives |= name.ends_with(".tar.bz2") || name.ends_with(".tar.gz");
        }
    }
    if archives {
        return Err(format!(
            "Le modèle « {} » ({}) est téléchargé mais son archive n'est pas extraite dans {}. Extrayez-la (par exemple `tar -xf <archive>` dans ce dossier) ou relancez le téléchargement depuis l'écran « Modèles ».",
            pick.name,
            pick.model_id,
            dir.display()
        ));
    }
    Err(missing_message(pick, &dir, " (fichiers incomplets)"))
}

/// Presence of a model on disk, for the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelPresence {
    #[serde(flatten)]
    pub pick: ModelPick,
    pub present: bool,
    /// Folder used (or expected).
    pub path: String,
    /// French explanation when the model cannot be used.
    pub problem: Option<String>,
    /// Not required to dictate (cleaning LLM and its runtime): without it the
    /// cleaning keeps the rules only.
    pub optional: bool,
}

/// Which models `profile` needs (see [`plan_models`]) and whether they are
/// on disk.
pub fn presence(
    root: Option<&Path>,
    profile: &LanguageProfile,
    chosen: Option<&ChosenConfiguration>,
    gpu: impl Into<GpuVerdicts>,
) -> Result<Vec<ModelPresence>, String> {
    let models = plan_models(profile, chosen, gpu)?;
    let row = |pick: &ModelPick, found: Result<PathBuf, String>, optional: bool| {
        let expected = root.map(|r| r.join(&pick.model_id));
        ModelPresence {
            pick: pick.clone(),
            present: found.is_ok(),
            path: found
                .as_ref()
                .ok()
                .or(expected.as_ref())
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            problem: found.err(),
            optional,
        }
    };
    let mut rows: Vec<ModelPresence> = models
        .all()
        .into_iter()
        .map(|pick| {
            let found = match root {
                Some(r) => locate(r, pick),
                None => Err(no_root_message()),
            };
            row(pick, found, false)
        })
        .collect();
    if let Some(cleaning) = &models.cleaning {
        let catalog = catalog()?;
        if let Some(entry) = catalog.get(&cleaning.model.model_id) {
            let found = match root {
                Some(r) => crate::llm::locate_gguf(r, entry),
                None => Err(no_root_message()),
            };
            rows.push(row(&cleaning.model, found, true));
        }
        if let Some(entry) = crate::llm::runtime_entry() {
            let found = match root {
                Some(r) => crate::llm::locate_runtime(r, entry),
                None => Err(no_root_message()),
            };
            rows.push(row(&runtime_pick(entry), found, true));
        }
    }
    Ok(rows)
}

fn no_root_message() -> String {
    "Dossier des modèles introuvable (dossier de données de l'application inaccessible et TA_MODELS_DIR non défini).".into()
}

fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Builds a VAD for a session (Silero is tiny: one per session, with the
/// silence setting of the latency slider).
pub type VadFactory = Arc<dyn Fn(VadConfig) -> ta_core::Result<Box<dyn Vad>> + Send + Sync>;

/// Engines loaded once and shared by successive sessions.
pub struct LoadedEngines {
    pub models: Option<LiveModels>,
    streaming: Arc<Mutex<Box<dyn StreamingAsr>>>,
    batch: Arc<dyn AsrEngine>,
    vad: VadFactory,
    /// Cleaning LLM (llama-server stops when the engines are dropped).
    pub cleaning: CleaningEngine,
}

impl LoadedEngines {
    pub fn new(
        models: Option<LiveModels>,
        streaming: Box<dyn StreamingAsr>,
        batch: Arc<dyn AsrEngine>,
        vad: VadFactory,
    ) -> Self {
        Self {
            models,
            streaming: Arc::new(Mutex::new(streaming)),
            batch,
            vad,
            cleaning: CleaningEngine::rules_only(CleaningStatus::rules(
                "aucun modèle d'IA locale n'est chargé",
                false,
            )),
        }
    }

    /// Sets the cleaning LLM.
    pub fn with_cleaning(mut self, cleaning: CleaningEngine) -> Self {
        self.cleaning = cleaning;
        self
    }

    /// Engines for one session: the shared streaming engine (reset), a new
    /// VAD, the shared pass-2 engine and `cleaner`.
    pub fn session_engines(
        &self,
        vad_config: VadConfig,
        cleaner: Arc<dyn Cleaner>,
    ) -> Result<LiveEngines, String> {
        lock(&self.streaming).reset();
        let vad = (self.vad)(vad_config).map_err(|e| french_engine_error("Silero VAD", &e))?;
        Ok(LiveEngines {
            streaming: Box::new(SharedStreaming(Arc::clone(&self.streaming))),
            vad,
            asr: Arc::clone(&self.batch),
            cleaner,
        })
    }
}

/// The shared streaming engine seen as an owned one by a pipeline. Only one
/// session runs at a time, so the lock is never contended.
struct SharedStreaming(Arc<Mutex<Box<dyn StreamingAsr>>>);

impl StreamingAsr for SharedStreaming {
    fn info(&self) -> EngineInfo {
        lock(&self.0).info()
    }
    fn push_audio(&mut self, samples: &[f32]) -> ta_core::Result<Option<Hypothesis>> {
        lock(&self.0).push_audio(samples)
    }
    fn finish_utterance(&mut self) -> ta_core::Result<Hypothesis> {
        lock(&self.0).finish_utterance()
    }
    fn reset(&mut self) {
        lock(&self.0).reset();
    }
}

/// Progress of a load, one step per model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadProgress {
    /// 1-based.
    pub step: usize,
    pub total: usize,
    pub name: String,
}

/// Loads the engines of a profile (blocking: seconds for real models).
pub trait EngineLoader: Send + Sync + 'static {
    fn load(
        &self,
        profile: &LanguageProfile,
        progress: &dyn Fn(LoadProgress),
    ) -> Result<LoadedEngines, String>;

    /// The models [`EngineLoader::load`] would load now, when the loader can
    /// tell cheaply. The manager reloads engines that no longer match (a new
    /// configuration chosen on the « Modèles » screen). `None`: no check.
    fn plan(&self, _profile: &LanguageProfile) -> Option<LiveModels> {
        None
    }
}

/// French message for an engine creation error.
pub fn french_engine_error(name: &str, e: &ta_core::Error) -> String {
    match e {
        ta_core::Error::Unsupported(m) if m.contains("not compiled") => format!(
            "Cette version de l'application n'inclut pas le moteur de reconnaissance vocale nécessaire à « {name} » (compilée sans la fonctionnalité « asr-sherpa »)."
        ),
        ta_core::Error::ModelUnavailable(m) => {
            format!(
                "Impossible de charger « {name} » : fichiers du modèle illisibles ou incomplets ({m})."
            )
        }
        other => format!("Impossible de charger « {name} » : {other}."),
    }
}

/// Loads the real engines from the models folder: sherpa-onnx on the CPU,
/// and Kyutai on the GPU when [`LiveGpu`] allows it.
pub struct DiskLoader {
    /// Models directory ([`crate::models::models_dir`]).
    pub root: Option<PathBuf>,
    /// Application config directory, holding `model-config.json`.
    pub config_dir: Option<PathBuf>,
    /// GPU state, shared with the `live_models` command.
    pub gpu: Arc<LiveGpu>,
}

/// Why a load failed.
enum LoadFailure {
    /// Kyutai could not run on the GPU (French reason): retry on the CPU.
    Gpu(String),
    /// Whisper could not run on the GPU (French reason): retry with the CPU
    /// final pass.
    FinalGpu(String),
    /// Anything else (French message).
    Other(String),
}

impl From<String> for LoadFailure {
    fn from(message: String) -> Self {
        LoadFailure::Other(message)
    }
}

/// Runs a GPU engine once on silence: CUDA kernels are compiled for the GPU
/// (PTX JIT, slow the first time) and GPU errors (memory, driver) surface
/// during the load rather than in the first dictation.
fn warm_up(engine: &mut dyn StreamingAsr) -> ta_core::Result<()> {
    engine.push_audio(&vec![0.0; ENGINE_SAMPLE_RATE as usize])?;
    engine.finish_utterance()?;
    engine.reset();
    Ok(())
}

/// [`warm_up`] for a batch engine (Whisper on the GPU).
fn warm_up_batch(engine: &dyn AsrEngine) -> ta_core::Result<()> {
    engine
        .transcribe(
            &vec![0.0; ENGINE_SAMPLE_RATE as usize],
            0.0,
            &ta_core::asr::AsrOptions::default(),
        )
        .map(drop)
}

impl DiskLoader {
    pub fn new(root: Option<PathBuf>, config_dir: Option<PathBuf>, gpu: Arc<LiveGpu>) -> Self {
        Self {
            root,
            config_dir,
            gpu,
        }
    }

    fn chosen(&self) -> Option<ChosenConfiguration> {
        read_chosen(self.config_dir.as_deref())
    }

    /// [`plan_models`] with [`CleaningPick::on_disk`] filled.
    fn plan_on_disk(
        &self,
        profile: &LanguageProfile,
        gpu: &GpuVerdicts,
    ) -> Result<LiveModels, String> {
        let mut models = plan_models(profile, self.chosen().as_ref(), gpu)?;
        if let (Some(cleaning), Some(root)) = (models.cleaning.as_mut(), self.root.as_deref()) {
            cleaning.on_disk = cleaning_files(root, cleaning).is_ok();
        }
        Ok(models)
    }

    fn load_with(
        &self,
        profile: &LanguageProfile,
        gpu: &GpuVerdicts,
        progress: &dyn Fn(LoadProgress),
    ) -> Result<LoadedEngines, LoadFailure> {
        let models = self.plan_on_disk(profile, gpu)?;
        let root = self.root.as_deref().ok_or_else(no_root_message)?;
        // Every missing model is reported at once.
        let located: Vec<Result<PathBuf, String>> =
            models.all().iter().map(|p| locate(root, p)).collect();
        let problems: Vec<&String> = located.iter().filter_map(|r| r.as_ref().err()).collect();
        if !problems.is_empty() {
            let message = problems.into_iter().cloned().collect::<Vec<_>>().join("\n");
            return Err(message.into());
        }
        let dirs: Vec<PathBuf> = located.into_iter().flatten().collect();
        let request = |pick: &ModelPick, dir: &Path| EngineRequest {
            options: EngineOptions::for_profile(profile),
            ..EngineRequest::new(pick.model_id.clone(), dir)
        };
        let reg = EngineRegistry;
        let llm_step = models
            .cleaning
            .as_ref()
            .is_some_and(|c| c.on_disk && c.placement.is_ok());
        let total = if llm_step { 4 } else { 3 };

        progress(LoadProgress {
            step: 1,
            total,
            name: models.vad.name.clone(),
        });
        let vad_request = request(&models.vad, &dirs[0]);
        // Checked once now so a broken file fails the load, not the session.
        reg.create_vad(&vad_request, VadConfig::default())
            .map_err(|e| french_engine_error(&models.vad.name, &e))?;
        let vad: VadFactory =
            Arc::new(move |config| EngineRegistry.create_vad(&vad_request, config));

        let on_gpu = models.streaming.gpu.is_some();
        progress(LoadProgress {
            step: 2,
            total,
            name: if on_gpu {
                format!("{} (carte graphique)", models.streaming.name)
            } else {
                models.streaming.name.clone()
            },
        });
        let mut streaming_request = request(&models.streaming, &dirs[1]);
        let streaming = match &gpu.live {
            GpuLive::Usable { dtype, .. } if on_gpu => {
                streaming_request.placement = LaunchPlacement {
                    placement: Placement::Gpu,
                    ..LaunchPlacement::default()
                };
                streaming_request.options.dtype = Some((*dtype).to_owned());
                let gpu_failure = |e: ta_core::Error| LoadFailure::Gpu(gpu::failure_reason(&e));
                let mut engine = reg
                    .create_streaming(&streaming_request)
                    .map_err(gpu_failure)?;
                warm_up(engine.as_mut()).map_err(gpu_failure)?;
                engine
            }
            _ => reg
                .create_streaming(&streaming_request)
                .map_err(|e| french_engine_error(&models.streaming.name, &e))?,
        };

        let final_on_gpu = models.batch.gpu.is_some() && gpu.final_pass.is_usable();
        progress(LoadProgress {
            step: 3,
            total,
            name: if final_on_gpu {
                format!("{} (carte graphique)", models.batch.name)
            } else {
                models.batch.name.clone()
            },
        });
        let mut batch_request = request(&models.batch, &dirs[2]);
        let batch: Arc<dyn AsrEngine> = if final_on_gpu {
            batch_request.placement = LaunchPlacement {
                placement: Placement::Gpu,
                ..LaunchPlacement::default()
            };
            let gpu_failure =
                |e: ta_core::Error| LoadFailure::FinalGpu(gpu::model_failure_reason(&e, "Whisper"));
            let engine = reg.create_batch(&batch_request).map_err(gpu_failure)?;
            warm_up_batch(engine.as_ref()).map_err(gpu_failure)?;
            Arc::from(engine)
        } else {
            Arc::from(
                reg.create_batch(&batch_request)
                    .map_err(|e| french_engine_error(&models.batch.name, &e))?,
            )
        };
        if llm_step && let Some(c) = &models.cleaning {
            progress(LoadProgress {
                step: 4,
                total,
                name: format!("{} (nettoyage)", c.model.name),
            });
        }
        let cleaning = load_cleaning(root, models.cleaning.as_ref());
        Ok(LoadedEngines::new(Some(models), streaming, batch, vad).with_cleaning(cleaning))
    }
}

/// The files of the cleaning LLM: llama-server and the GGUF model.
fn cleaning_files(root: &Path, cleaning: &CleaningPick) -> Result<(PathBuf, PathBuf), String> {
    let catalog = catalog()?;
    let entry = catalog
        .get(&cleaning.model.model_id)
        .ok_or_else(|| format!("Modèle inconnu : {}", cleaning.model.model_id))?;
    let model = crate::llm::locate_gguf(root, entry);
    let server = crate::llm::runtime_entry()
        .ok_or_else(|| "aucun moteur llama.cpp n'est publié pour ce système".to_owned())
        .and_then(|runtime| crate::llm::locate_runtime(root, runtime));
    match (server, model) {
        (Ok(server), Ok(model)) => Ok((server, model)),
        (server, model) => Err([server.err(), model.err()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")),
    }
}

/// Starts the cleaning LLM, or says why the rules alone will clean. Never
/// fails the load: the dictation works without it.
fn load_cleaning(root: &Path, cleaning: Option<&CleaningPick>) -> CleaningEngine {
    let Some(cleaning) = cleaning else {
        return CleaningEngine::rules_only(CleaningStatus::rules(
            "aucun modèle de nettoyage au catalogue pour cette langue",
            false,
        ));
    };
    let placement = match &cleaning.placement {
        Ok(p) => *p,
        Err(reason) => return CleaningEngine::rules_only(CleaningStatus::rules(reason, false)),
    };
    let (server, model) = match cleaning_files(root, cleaning) {
        Ok(files) => files,
        Err(reason) => return CleaningEngine::rules_only(CleaningStatus::rules(reason, true)),
    };
    let launch = CleaningLaunch {
        server,
        model,
        model_name: cleaning.model.name.clone(),
        placement,
        variant: crate::llm::runtime_variant(),
    };
    crate::llm::start_cleaning(&launch)
        .unwrap_or_else(|reason| CleaningEngine::rules_only(CleaningStatus::rules(reason, false)))
}

impl EngineLoader for DiskLoader {
    fn plan(&self, profile: &LanguageProfile) -> Option<LiveModels> {
        self.plan_on_disk(profile, &self.gpu.verdicts()).ok()
    }

    fn load(
        &self,
        profile: &LanguageProfile,
        progress: &dyn Fn(LoadProgress),
    ) -> Result<LoadedEngines, String> {
        // A GPU failure is remembered (the plan now names the CPU stand-in,
        // with the reason) and the load is retried: at most once per GPU
        // model (Kyutai, then Whisper).
        let mut attempts = 0;
        loop {
            attempts += 1;
            match self.load_with(profile, &self.gpu.verdicts(), progress) {
                Ok(engines) => return Ok(engines),
                Err(LoadFailure::Other(message)) => return Err(message),
                Err(LoadFailure::Gpu(m) | LoadFailure::FinalGpu(m)) if attempts >= 3 => {
                    return Err(m);
                }
                Err(LoadFailure::Gpu(reason)) => {
                    eprintln!("live: Kyutai on the GPU failed, CPU fallback: {reason}");
                    self.gpu.record_failure(reason);
                }
                Err(LoadFailure::FinalGpu(reason)) => {
                    eprintln!("live: Whisper on the GPU failed, CPU final pass: {reason}");
                    self.gpu.record_final_failure(reason);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::tests::{GPU_BUILD, fake, rtx};

    /// Builds without CUDA.
    fn cpu() -> GpuLive {
        GpuLive::Unusable(gpu::NO_GPU_BUILD.into())
    }

    fn cpu_gpu() -> LiveGpu {
        fake(
            gpu::BuildGpu {
                cuda: false,
                whisper_cuda: false,
                compute_cap: None,
            },
            None,
        )
    }

    fn ids(m: &LiveModels) -> [&str; 3] {
        [&m.vad.model_id, &m.streaming.model_id, &m.batch.model_id]
    }

    #[test]
    fn models_per_profile() {
        let mixed = pick_models(&LanguageProfile::FrEnMixed, &cpu()).unwrap();
        assert_eq!(
            ids(&mixed),
            [
                "silero-vad-v6",
                "nemotron-3.5-asr-streaming-0.6b",
                "qwen3-asr-0.6b"
            ]
        );
        for p in [LanguageProfile::French, LanguageProfile::English] {
            let m = pick_models(&p, &cpu()).unwrap();
            assert_eq!(
                ids(&m),
                [
                    "silero-vad-v6",
                    "nemotron-3.5-asr-streaming-0.6b",
                    "parakeet-tdt-0.6b-v3"
                ]
            );
        }
        let err = pick_models(&LanguageProfile::Other { lang: None }, &cpu()).unwrap_err();
        assert!(err.contains("pas de dictée en direct"), "{err}");
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ta-desktop-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn locate_accepts_a_nested_archive_folder() {
        let root = tmp("nested");
        let pick = pick_models(&LanguageProfile::French, &cpu()).unwrap().batch;
        let err = locate(&root, &pick).unwrap_err();
        assert!(
            err.contains("Parakeet") && err.contains("« Modèles »"),
            "{err}"
        );

        let dir = root.join(&pick.model_id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sherpa-onnx-nemo-parakeet.tar.bz2"), b"x").unwrap();
        let err = locate(&root, &pick).unwrap_err();
        assert!(err.contains("archive n'est pas extraite"), "{err}");

        let nested = dir.join("sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8");
        std::fs::create_dir_all(&nested).unwrap();
        for f in [
            "encoder.int8.onnx",
            "decoder.int8.onnx",
            "joiner.int8.onnx",
            "tokens.txt",
        ] {
            std::fs::write(nested.join(f), b"x").unwrap();
        }
        assert_eq!(locate(&root, &pick).unwrap(), nested);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn chosen(profile: LanguageProfile, models: &[(&str, &str)]) -> ChosenConfiguration {
        ChosenConfiguration {
            version: 1,
            tier: "balanced".into(),
            profile,
            chosen_at: 0,
            models: models
                .iter()
                .map(|(role, id)| crate::lab::ChosenModel {
                    role: (*role).into(),
                    model_id: (*id).into(),
                    model_name: String::new(),
                })
                .collect(),
            configuration: serde_json::Value::Null,
        }
    }

    #[test]
    fn chosen_configuration_drives_the_models() {
        let mixed = LanguageProfile::FrEnMixed;
        // No file, or a file for another profile: catalog defaults.
        assert_eq!(
            plan_models(&mixed, None, &cpu()).unwrap(),
            pick_models(&mixed, &cpu()).unwrap()
        );
        let french = chosen(
            LanguageProfile::French,
            &[("final_stt", "parakeet-tdt-0.6b-v3")],
        );
        assert_eq!(
            plan_models(&mixed, Some(&french), &cpu()).unwrap(),
            pick_models(&mixed, &cpu()).unwrap()
        );

        // Models this build cannot load (Kyutai: candle; Qwen3-ASR 1.7B:
        // transcribe.cpp) fall back to the defaults, and say so.
        let quality = chosen(
            mixed.clone(),
            &[
                ("live_stt", "kyutai-stt-1b-en_fr"),
                ("cleaning", "qwen3.5-4b-q4_k_m"),
                ("final_stt", "qwen3-asr-1.7b"),
            ],
        );
        let m = plan_models(&mixed, Some(&quality), &cpu()).unwrap();
        assert_eq!(
            ids(&m),
            [
                "silero-vad-v6",
                "nemotron-3.5-asr-streaming-0.6b",
                "qwen3-asr-0.6b"
            ]
        );
        assert!(m.vad.replaces.is_none());
        assert!(m.streaming.replaces.as_deref().unwrap().contains("Kyutai"));
        assert!(m.batch.replaces.as_deref().unwrap().contains("1.7B"));

        // A loadable chosen model is used as is.
        let light = chosen(
            mixed.clone(),
            &[
                ("live_stt", "nemotron-3.5-asr-streaming-0.6b"),
                ("final_stt", "qwen3-asr-0.6b"),
            ],
        );
        let m = plan_models(&mixed, Some(&light), &cpu()).unwrap();
        assert!(m.all().iter().all(|p| p.replaces.is_none()));
        assert_eq!(m.batch.model_id, "qwen3-asr-0.6b");
    }

    #[test]
    fn locate_finds_files_kept_at_their_upstream_path() {
        let root = tmp("silero");
        let pick = pick_models(&LanguageProfile::French, &cpu()).unwrap().vad;
        let data = root.join(&pick.model_id).join("src/silero_vad/data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("silero_vad.onnx"), b"x").unwrap();
        assert_eq!(locate(&root, &pick).unwrap(), data);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn disk_loader_names_every_missing_model() {
        let root = tmp("missing");
        let loader = DiskLoader::new(Some(root.clone()), None, Arc::new(cpu_gpu()));
        let err = loader
            .load(&LanguageProfile::FrEnMixed, &|_| {})
            .err()
            .unwrap();
        assert_eq!(err.lines().count(), 3, "{err}");
        assert!(err.contains("Qwen3-ASR 0.6B"), "{err}");
        assert!(err.contains("Téléchargez-le depuis l'écran « Modèles »"));
        let presence = presence(Some(&root), &LanguageProfile::French, None, &cpu()).unwrap();
        assert!(presence.iter().all(|p| !p.present && p.problem.is_some()));
        std::fs::remove_dir_all(root).unwrap();
    }

    fn usable() -> GpuLive {
        gpu::verdict(&GPU_BUILD, Some(&rtx((8, 6), 6144)))
    }

    fn quality_mixed() -> ChosenConfiguration {
        chosen(
            LanguageProfile::FrEnMixed,
            &[
                ("live_stt", "kyutai-stt-1b-en_fr"),
                ("cleaning", "qwen3.5-2b-q4_k_m"),
                ("final_stt", "qwen3-asr-0.6b"),
            ],
        )
    }

    #[test]
    fn gpu_build_runs_kyutai_live_and_keeps_the_cpu_final_pass() {
        let gpu = usable();
        let mixed = LanguageProfile::FrEnMixed;
        let m = pick_models(&mixed, &gpu).unwrap();
        assert_eq!(
            ids(&m),
            ["silero-vad-v6", "kyutai-stt-1b-en_fr", "qwen3-asr-0.6b"]
        );
        assert_eq!(
            m.streaming.gpu.as_deref(),
            Some("NVIDIA GeForce RTX test · bf16")
        );
        assert!(m.batch.gpu.is_none() && m.vad.gpu.is_none());

        // The chosen configuration: Kyutai as is, nothing replaced.
        let m = plan_models(&mixed, Some(&quality_mixed()), &gpu).unwrap();
        assert_eq!(
            ids(&m),
            ["silero-vad-v6", "kyutai-stt-1b-en_fr", "qwen3-asr-0.6b"]
        );
        assert!(m.all().iter().all(|p| p.replaces.is_none()));
        // Kyutai is never the final pass of the live dictation, even when
        // chosen for it: it stays on the CPU (Qwen3-ASR 0.6B).
        let kyutai_final = chosen(
            mixed.clone(),
            &[
                ("live_stt", "kyutai-stt-1b-en_fr"),
                ("final_stt", "kyutai-stt-1b-en_fr"),
            ],
        );
        let m = plan_models(&mixed, Some(&kyutai_final), &gpu).unwrap();
        assert_eq!(m.batch.model_id, "qwen3-asr-0.6b");
        assert!(m.batch.reason.is_none());

        // A configuration with Nemotron live is honoured.
        let light = chosen(
            mixed.clone(),
            &[("live_stt", "nemotron-3.5-asr-streaming-0.6b")],
        );
        let m = plan_models(&mixed, Some(&light), &gpu).unwrap();
        assert_eq!(m.streaming.model_id, "nemotron-3.5-asr-streaming-0.6b");
        assert!(m.streaming.gpu.is_none());

        // Monolingual profiles do not change.
        let m = pick_models(&LanguageProfile::French, &gpu).unwrap();
        assert_eq!(
            ids(&m),
            [
                "silero-vad-v6",
                "nemotron-3.5-asr-streaming-0.6b",
                "parakeet-tdt-0.6b-v3"
            ]
        );
    }

    /// Both GPU models usable (GPU build, RTX 3060 Laptop).
    fn both() -> GpuVerdicts {
        let gpu = fake(GPU_BUILD, Some(rtx((8, 6), 6144)));
        gpu.verdicts()
    }

    #[test]
    fn gpu_build_runs_whisper_for_the_final_pass() {
        let mixed = LanguageProfile::FrEnMixed;
        let v = both();
        for profile in [mixed.clone(), LanguageProfile::French] {
            let m = pick_models(&profile, &v).unwrap();
            assert_eq!(m.batch.model_id, "whisper-large-v3-turbo", "{profile:?}");
            assert_eq!(m.batch.gpu.as_deref(), Some("NVIDIA GeForce RTX test"));
            assert!(m.batch.replaces.is_none() && m.batch.reason.is_none());
        }
        let m = pick_models(&mixed, &v).unwrap();
        assert_eq!(m.streaming.model_id, "kyutai-stt-1b-en_fr");

        // The calibration's choice is honoured: Whisper when it names it,
        // a CPU model when it names one (Light tier).
        let quality = chosen(
            mixed.clone(),
            &[
                ("live_stt", "kyutai-stt-1b-en_fr"),
                ("final_stt", "whisper-large-v3-turbo"),
            ],
        );
        let m = plan_models(&mixed, Some(&quality), &v).unwrap();
        assert_eq!(m.batch.model_id, "whisper-large-v3-turbo");
        assert!(m.batch.replaces.is_none());
        let m = plan_models(&mixed, Some(&quality_mixed()), &v).unwrap();
        assert_eq!(m.batch.model_id, "qwen3-asr-0.6b");
        // Not loadable (transcribe.cpp): the default, Whisper, stands in.
        let big = chosen(mixed.clone(), &[("final_stt", "qwen3-asr-1.7b")]);
        let m = plan_models(&mixed, Some(&big), &v).unwrap();
        assert_eq!(m.batch.model_id, "whisper-large-v3-turbo");
        assert!(m.batch.replaces.is_some() && m.batch.reason.is_none());

        // Import and other callers that pass the live verdict only: CPU.
        let m = pick_models(&mixed, &usable()).unwrap();
        assert_eq!(m.batch.model_id, "qwen3-asr-0.6b");
        assert!(m.batch.replaces.is_none());
    }

    #[test]
    fn whisper_failure_keeps_kyutai_and_says_why() {
        let mixed = LanguageProfile::FrEnMixed;
        let gpu = fake(GPU_BUILD, Some(rtx((8, 6), 6144)));
        gpu.record_final_failure("carte graphique non utilisable : mémoire".into());
        let v = gpu.verdicts();
        for profile in [mixed.clone(), LanguageProfile::French] {
            let m = pick_models(&profile, &v).unwrap();
            assert_ne!(m.batch.model_id, "whisper-large-v3-turbo");
            assert!(m.batch.gpu.is_none());
            assert!(m.batch.replaces.as_deref().unwrap().contains("Whisper"));
            assert_eq!(
                m.batch.reason.as_deref(),
                Some("carte graphique non utilisable : mémoire")
            );
        }
        let m = pick_models(&mixed, &v).unwrap();
        assert_eq!(m.streaming.model_id, "kyutai-stt-1b-en_fr");
        assert_eq!(m.batch.model_id, "qwen3-asr-0.6b");

        // A configuration naming Whisper: replaced, with the reason.
        let quality = chosen(mixed.clone(), &[("final_stt", "whisper-large-v3-turbo")]);
        let m = plan_models(&mixed, Some(&quality), &v).unwrap();
        assert_eq!(m.batch.model_id, "qwen3-asr-0.6b");
        assert!(m.batch.reason.as_deref().unwrap().contains("mémoire"));

        // CPU builds stay quiet about Whisper.
        let m = pick_models(&LanguageProfile::French, &cpu()).unwrap();
        assert_eq!(m.batch.model_id, "parakeet-tdt-0.6b-v3");
        assert!(m.batch.replaces.is_none() && m.batch.reason.is_none());
    }

    #[test]
    fn unusable_gpu_falls_back_to_nemotron_and_says_why() {
        let mixed = LanguageProfile::FrEnMixed;
        for (gpu, start) in [
            (cpu(), "version sans carte graphique"),
            (
                gpu::verdict(&GPU_BUILD, Some(&rtx((7, 5), 6144))),
                "carte graphique non utilisable : ",
            ),
        ] {
            let m = plan_models(&mixed, Some(&quality_mixed()), &gpu).unwrap();
            assert_eq!(m.streaming.model_id, "nemotron-3.5-asr-streaming-0.6b");
            assert!(m.streaming.replaces.as_deref().unwrap().contains("Kyutai"));
            let reason = m.streaming.reason.as_deref().unwrap();
            assert!(reason.starts_with(start), "{reason}");
            assert!(m.streaming.gpu.is_none());
        }
        // Not a GPU matter (transcribe.cpp): no specific reason.
        let big = chosen(mixed.clone(), &[("final_stt", "qwen3-asr-1.7b")]);
        let m = plan_models(&mixed, Some(&big), &usable()).unwrap();
        assert!(m.batch.replaces.is_some() && m.batch.reason.is_none());
    }

    #[test]
    fn required_models_follow_the_gpu() {
        let root = tmp("gpu-presence");
        let mixed = LanguageProfile::FrEnMixed;
        let config = quality_mixed();
        let listed = |gpu: &GpuLive| -> Vec<String> {
            presence(Some(&root), &mixed, Some(&config), gpu)
                .unwrap()
                .into_iter()
                .map(|p| p.pick.model_id)
                .collect()
        };
        // GPU build: Kyutai is required (to download), Nemotron is not.
        let with_gpu = listed(&usable());
        assert!(with_gpu.contains(&"kyutai-stt-1b-en_fr".to_owned()));
        assert!(!with_gpu.contains(&"nemotron-3.5-asr-streaming-0.6b".to_owned()));
        // Fallback: Nemotron instead.
        let without = listed(&cpu());
        assert!(!without.contains(&"kyutai-stt-1b-en_fr".to_owned()));
        assert!(without.contains(&"nemotron-3.5-asr-streaming-0.6b".to_owned()));

        // The loader lists a missing Kyutai like any other model.
        let gpu = Arc::new(fake(GPU_BUILD, Some(rtx((8, 6), 6144))));
        let loader = DiskLoader::new(Some(root.clone()), None, Arc::clone(&gpu));
        let err = loader.load(&mixed, &|_| {}).err().unwrap();
        assert!(err.contains("Kyutai"), "{err}");
        assert!(
            gpu.status().is_usable(),
            "a missing file is not a GPU failure"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_gpu_failure_switches_the_plan_to_the_cpu() {
        let config_dir = tmp("gpu-failure");
        crate::lab::write_json(&config_dir.join(MODEL_CONFIG_FILE), &quality_mixed()).unwrap();
        let gpu = Arc::new(fake(GPU_BUILD, Some(rtx((8, 6), 6144))));
        let loader = DiskLoader::new(None, Some(config_dir.clone()), Arc::clone(&gpu));
        let mixed = LanguageProfile::FrEnMixed;
        let before = loader.plan(&mixed).unwrap();
        assert_eq!(before.streaming.model_id, "kyutai-stt-1b-en_fr");

        gpu.record_failure(gpu::failure_reason(&ta_core::Error::Inference(
            "CUDA_ERROR_OUT_OF_MEMORY".into(),
        )));
        let after = loader.plan(&mixed).unwrap();
        assert_eq!(after.streaming.model_id, "nemotron-3.5-asr-streaming-0.6b");
        assert!(
            after
                .streaming
                .reason
                .as_deref()
                .unwrap()
                .contains("mémoire de la carte graphique")
        );
        assert_eq!(after.batch, before.batch);
        std::fs::remove_dir_all(config_dir).unwrap();
    }
}
