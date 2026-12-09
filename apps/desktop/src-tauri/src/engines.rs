//! Engines of the live dictation: which models a language profile needs,
//! where their files are, and loading them once so every dictation reuses
//! them.
//!
//! The models come from the configuration chosen on the « Modèles » screen
//! (`model-config.json`, see [`crate::lab`]) when there is one for the
//! profile, else from the catalog defaults ([`pick_models`]). They live in
//! [`crate::models::models_dir`]`/<catalog id>/`. Nothing is ever
//! downloaded here: a missing model is a clear error that names it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use ta_asr::registry::{self, EngineOptions, EngineRegistry, EngineRequest};
use ta_core::asr::{AsrEngine, EngineInfo, Hypothesis, StreamingAsr};
use ta_core::lang::LanguageProfile;
use ta_core::vad::{Vad, VadConfig};
use ta_models::{Catalog, ModelEntry, Role, Runtime};
use ta_pipeline::{Cleaner, LiveEngines};

use crate::lab::{ChosenConfiguration, MODEL_CONFIG_FILE};

/// Role of a model in the live pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Vad,
    LivePass1,
    FinalPass2,
}

impl ModelRole {
    /// Matching catalog role.
    fn catalog_role(self) -> Role {
        match self {
            ModelRole::Vad => Role::Vad,
            ModelRole::LivePass1 => Role::LivePass1,
            ModelRole::FinalPass2 => Role::FinalPass2,
        }
    }

    /// Role name in `model-config.json` (`ta_models::PlanRole`); the VAD is
    /// not part of the calibrated plan.
    fn plan_role(self) -> Option<&'static str> {
        match self {
            ModelRole::Vad => None,
            ModelRole::LivePass1 => Some("live_stt"),
            ModelRole::FinalPass2 => Some("final_stt"),
        }
    }

    /// Whether the `ta-asr` engine can play this role.
    fn fits(self, spec: &registry::EngineSpec) -> bool {
        match self {
            ModelRole::Vad => spec.vad,
            ModelRole::LivePass1 => spec.streaming,
            ModelRole::FinalPass2 => spec.batch,
        }
    }

    /// Whether the live dictation of this build can load `entry` for this
    /// role under `profile`: a sherpa-onnx model (the CPU runtime compiled
    /// into the app; Kyutai needs the `kyutai` feature and a GPU to be
    /// real-time, doc 06; transcribe.cpp is not integrated yet) that
    /// `ta-asr` can build for the role.
    fn can_load(self, entry: &ModelEntry, profile: &LanguageProfile) -> bool {
        entry.runtime == Some(Runtime::SherpaOnnx)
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
}

/// The three models of a live session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveModels {
    pub vad: ModelPick,
    pub streaming: ModelPick,
    pub batch: ModelPick,
}

impl LiveModels {
    pub fn all(&self) -> [&ModelPick; 3] {
        [&self.vad, &self.streaming, &self.batch]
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
/// live profile, then Parakeet TDT v3 for French and English, and
/// Qwen3-ASR 0.6B for the mixed profile (Parakeet translates mixed
/// French/English into English, doc 06 §1.1, so the catalog does not list
/// it for `fr_en_mixed`; Kyutai and Qwen3-ASR 1.7B are not sherpa-onnx).
pub fn pick_models(profile: &LanguageProfile) -> Result<LiveModels, String> {
    live_check(profile)?;
    let catalog = catalog()?;
    let pick = |role: ModelRole| -> Result<ModelPick, String> {
        catalog
            .for_profile(profile, role.catalog_role())
            .into_iter()
            .find(|m| role.can_load(m, profile))
            .map(|m| ModelPick {
                role,
                model_id: m.id.clone(),
                name: m.name.clone(),
                replaces: None,
            })
            .ok_or_else(|| {
                format!(
                    "Aucun modèle du catalogue ne peut tenir le rôle « {:?} » pour le profil « {} ».",
                    role.catalog_role(),
                    profile_label(profile)
                )
            })
    };
    Ok(LiveModels {
        vad: pick(ModelRole::Vad)?,
        streaming: pick(ModelRole::LivePass1)?,
        batch: pick(ModelRole::FinalPass2)?,
    })
}

/// Models of the live pipeline for `profile`, honouring the configuration
/// chosen on the « Modèles » screen.
///
/// `chosen` applies only when it was made for the same profile (its models
/// are calibrated per profile). Its `live_stt` and `final_stt` models are
/// used when this build can load them; otherwise the catalog default of the
/// role is used and [`ModelPick::replaces`] names the chosen model, so the
/// UI can say so. The VAD is always the catalog default. The `cleaning`
/// model is not used yet: the live cleaner runs its rules only.
pub fn plan_models(
    profile: &LanguageProfile,
    chosen: Option<&ChosenConfiguration>,
) -> Result<LiveModels, String> {
    let defaults = pick_models(profile)?;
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
            Some(entry) if default.role.can_load(entry, profile) => ModelPick {
                role: default.role,
                model_id: entry.id.clone(),
                name: entry.name.clone(),
                replaces: None,
            },
            entry => {
                let name = entry
                    .map(|e| e.name.clone())
                    .or_else(|| (!wanted.model_name.is_empty()).then(|| wanted.model_name.clone()))
                    .unwrap_or_else(|| wanted.model_id.clone());
                ModelPick {
                    replaces: Some(name),
                    ..default
                }
            }
        }
    };
    Ok(LiveModels {
        vad: defaults.vad,
        streaming: apply(defaults.streaming),
        batch: apply(defaults.batch),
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
}

/// Which models `profile` needs (see [`plan_models`]) and whether they are
/// on disk.
pub fn presence(
    root: Option<&Path>,
    profile: &LanguageProfile,
    chosen: Option<&ChosenConfiguration>,
) -> Result<Vec<ModelPresence>, String> {
    let models = plan_models(profile, chosen)?;
    Ok(models
        .all()
        .into_iter()
        .map(|pick| {
            let expected = root.map(|r| r.join(&pick.model_id));
            let found = match root {
                Some(r) => locate(r, pick),
                None => Err(no_root_message()),
            };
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
            }
        })
        .collect())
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
        }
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

/// Loads the real engines (sherpa-onnx, CPU) from the models folder.
pub struct DiskLoader {
    /// Models directory ([`crate::models::models_dir`]).
    pub root: Option<PathBuf>,
    /// Application config directory, holding `model-config.json`.
    pub config_dir: Option<PathBuf>,
}

impl DiskLoader {
    fn chosen(&self) -> Option<ChosenConfiguration> {
        read_chosen(self.config_dir.as_deref())
    }
}

impl EngineLoader for DiskLoader {
    fn plan(&self, profile: &LanguageProfile) -> Option<LiveModels> {
        plan_models(profile, self.chosen().as_ref()).ok()
    }

    fn load(
        &self,
        profile: &LanguageProfile,
        progress: &dyn Fn(LoadProgress),
    ) -> Result<LoadedEngines, String> {
        let models = plan_models(profile, self.chosen().as_ref())?;
        let root = self.root.as_deref().ok_or_else(no_root_message)?;
        // Every missing model is reported at once.
        let located: Vec<Result<PathBuf, String>> =
            models.all().iter().map(|p| locate(root, p)).collect();
        let problems: Vec<&String> = located.iter().filter_map(|r| r.as_ref().err()).collect();
        if !problems.is_empty() {
            return Err(problems.into_iter().cloned().collect::<Vec<_>>().join("\n"));
        }
        let dirs: Vec<PathBuf> = located.into_iter().flatten().collect();
        let request = |pick: &ModelPick, dir: &Path| EngineRequest {
            options: EngineOptions::for_profile(profile),
            ..EngineRequest::new(pick.model_id.clone(), dir)
        };
        let reg = EngineRegistry;
        let total = 3;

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

        progress(LoadProgress {
            step: 2,
            total,
            name: models.streaming.name.clone(),
        });
        let streaming = reg
            .create_streaming(&request(&models.streaming, &dirs[1]))
            .map_err(|e| french_engine_error(&models.streaming.name, &e))?;

        progress(LoadProgress {
            step: 3,
            total,
            name: models.batch.name.clone(),
        });
        let batch: Arc<dyn AsrEngine> = Arc::from(
            reg.create_batch(&request(&models.batch, &dirs[2]))
                .map_err(|e| french_engine_error(&models.batch.name, &e))?,
        );
        Ok(LoadedEngines::new(Some(models), streaming, batch, vad))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(m: &LiveModels) -> [&str; 3] {
        [&m.vad.model_id, &m.streaming.model_id, &m.batch.model_id]
    }

    #[test]
    fn models_per_profile() {
        let mixed = pick_models(&LanguageProfile::FrEnMixed).unwrap();
        assert_eq!(
            ids(&mixed),
            [
                "silero-vad-v6",
                "nemotron-3.5-asr-streaming-0.6b",
                "qwen3-asr-0.6b"
            ]
        );
        for p in [LanguageProfile::French, LanguageProfile::English] {
            let m = pick_models(&p).unwrap();
            assert_eq!(
                ids(&m),
                [
                    "silero-vad-v6",
                    "nemotron-3.5-asr-streaming-0.6b",
                    "parakeet-tdt-0.6b-v3"
                ]
            );
        }
        let err = pick_models(&LanguageProfile::Other { lang: None }).unwrap_err();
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
        let pick = pick_models(&LanguageProfile::French).unwrap().batch;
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
            plan_models(&mixed, None).unwrap(),
            pick_models(&mixed).unwrap()
        );
        let french = chosen(
            LanguageProfile::French,
            &[("final_stt", "parakeet-tdt-0.6b-v3")],
        );
        assert_eq!(
            plan_models(&mixed, Some(&french)).unwrap(),
            pick_models(&mixed).unwrap()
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
        let m = plan_models(&mixed, Some(&quality)).unwrap();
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
        let m = plan_models(&mixed, Some(&light)).unwrap();
        assert!(m.all().iter().all(|p| p.replaces.is_none()));
        assert_eq!(m.batch.model_id, "qwen3-asr-0.6b");
    }

    #[test]
    fn locate_finds_files_kept_at_their_upstream_path() {
        let root = tmp("silero");
        let pick = pick_models(&LanguageProfile::French).unwrap().vad;
        let data = root.join(&pick.model_id).join("src/silero_vad/data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("silero_vad.onnx"), b"x").unwrap();
        assert_eq!(locate(&root, &pick).unwrap(), data);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn disk_loader_names_every_missing_model() {
        let root = tmp("missing");
        let loader = DiskLoader {
            root: Some(root.clone()),
            config_dir: None,
        };
        let err = loader
            .load(&LanguageProfile::FrEnMixed, &|_| {})
            .err()
            .unwrap();
        assert_eq!(err.lines().count(), 3, "{err}");
        assert!(err.contains("Qwen3-ASR 0.6B"), "{err}");
        assert!(err.contains("Téléchargez-le depuis l'écran « Modèles »"));
        let presence = presence(Some(&root), &LanguageProfile::French, None).unwrap();
        assert!(presence.iter().all(|p| !p.present && p.problem.is_some()));
        std::fs::remove_dir_all(root).unwrap();
    }
}
