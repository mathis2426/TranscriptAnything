//! Engines of the live dictation: which models a language profile needs
//! (picked from `models/catalog.json`), where their files are, and loading
//! them once so every dictation reuses them.
//!
//! Models live in `<models root>/<catalog id>/`, the root being
//! `$TA_MODELS_DIR` when set (development) or `<app data dir>/models` (where
//! the « Modèles » screen downloads them). Nothing is ever downloaded here: a
//! missing model is a clear error that names it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use ta_asr::registry::{self, EngineOptions, EngineRegistry, EngineRequest};
use ta_core::asr::{AsrEngine, EngineInfo, Hypothesis, StreamingAsr};
use ta_core::lang::LanguageProfile;
use ta_core::vad::{Vad, VadConfig};
use ta_pipeline::{Cleaner, LiveEngines};

/// The model catalog, compiled in (the « Modèles » screen uses the same file).
const CATALOG: &str = include_str!("../../../../models/catalog.json");

/// Role of a model in the live pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Vad,
    LivePass1,
    FinalPass2,
}

impl ModelRole {
    /// Role name in the catalog's `roles` lists.
    fn catalog_role(self) -> &'static str {
        match self {
            ModelRole::Vad => "vad",
            ModelRole::LivePass1 => "live_pass1",
            ModelRole::FinalPass2 => "final_pass2",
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
}

/// A model chosen for a role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelPick {
    pub role: ModelRole,
    /// Catalog id, also the folder name under the models root.
    pub model_id: String,
    /// Display name from the catalog.
    pub name: String,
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

#[derive(Deserialize)]
struct CatalogFile {
    models: Vec<CatalogModel>,
}

#[derive(Deserialize)]
struct CatalogModel {
    id: String,
    name: String,
    #[serde(default)]
    runtime: Option<String>,
    #[serde(default)]
    profiles: Vec<String>,
    #[serde(default)]
    roles: Vec<String>,
    #[serde(default)]
    status: Option<String>,
}

fn profile_key(profile: &LanguageProfile) -> &'static str {
    match profile {
        LanguageProfile::FrEnMixed => "fr_en_mixed",
        LanguageProfile::French => "french",
        LanguageProfile::English => "english",
        LanguageProfile::Other { .. } => "other",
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

/// Picks the models of the live pipeline for `profile` from the catalog.
///
/// For each role, the candidates are the catalog entries that list the role
/// and the profile, run on **sherpa-onnx** (the CPU runtime compiled into the
/// app; Kyutai needs the `kyutai` feature and a GPU to be real-time, doc 06)
/// and that `ta-asr` can build for that role. `default` entries win over
/// `candidate` ones; `rejected` entries are never used. With the current
/// catalog: Silero VAD + Nemotron 3.5 Streaming for every live profile, then
/// Parakeet TDT v3 for French and English, and Qwen3-ASR 0.6B for the mixed
/// profile (Parakeet translates mixed French/English into English, doc 06
/// §1.1, so the catalog does not list it for `fr_en_mixed`).
pub fn pick_models(profile: &LanguageProfile) -> Result<LiveModels, String> {
    if !profile.supports_live() {
        return Err(format!(
            "Le profil « {} » n'a pas de dictée en direct : choisissez Français, Anglais ou Français + anglais mélangés.",
            profile_label(profile)
        ));
    }
    let catalog: CatalogFile = serde_json::from_str(CATALOG)
        .map_err(|e| format!("Catalogue des modèles illisible : {e}"))?;
    let key = profile_key(profile);
    let pick = |role: ModelRole| -> Result<ModelPick, String> {
        let mut candidates: Vec<(u8, &CatalogModel)> = catalog
            .models
            .iter()
            .filter(|m| m.runtime.as_deref() == Some("sherpa_onnx"))
            .filter(|m| m.profiles.iter().any(|p| p == key))
            .filter(|m| m.roles.iter().any(|r| r == role.catalog_role()))
            .filter(|m| registry::spec(&m.id).is_some_and(|s| role.fits(s)))
            .filter_map(|m| {
                let rank = match m.status.as_deref() {
                    Some("default") => 0,
                    Some("rejected") => return None,
                    _ => 1,
                };
                Some((rank, m))
            })
            .collect();
        // Stable: catalog order among models of the same status.
        candidates.sort_by_key(|(rank, _)| *rank);
        candidates
            .first()
            .map(|(_, m)| ModelPick {
                role,
                model_id: m.id.clone(),
                name: m.name.clone(),
            })
            .ok_or_else(|| {
                format!(
                    "Aucun modèle du catalogue ne peut tenir le rôle « {} » pour le profil « {} ».",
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

/// Root folder of the models: `$TA_MODELS_DIR` if set and not empty, else
/// `<app data dir>/models`.
pub fn models_root(app_data_dir: Option<PathBuf>) -> Option<PathBuf> {
    match std::env::var_os("TA_MODELS_DIR") {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => app_data_dir.map(|d| d.join("models")),
    }
}

fn missing_message(pick: &ModelPick, dir: &Path, detail: &str) -> String {
    format!(
        "Le modèle « {} » ({}) est introuvable{detail} dans {}. Téléchargez-le depuis l'écran « Modèles ».",
        pick.name,
        pick.model_id,
        dir.display()
    )
}

/// Finds the folder holding the files of `pick`: `<root>/<id>/` itself, or
/// its only sub-folder that holds them (an upstream archive extracted in
/// place keeps its top-level folder).
pub fn locate(root: &Path, pick: &ModelPick) -> Result<PathBuf, String> {
    let spec = registry::spec(&pick.model_id)
        .ok_or_else(|| format!("Modèle inconnu du moteur : {}", pick.model_id))?;
    let dir = root.join(&pick.model_id);
    if !dir.is_dir() {
        return Err(missing_message(pick, &dir, ""));
    }
    if registry::resolve_files(spec, &dir).is_ok() {
        return Ok(dir);
    }
    let mut archives = false;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && registry::resolve_files(spec, &path).is_ok() {
                return Ok(path);
            }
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

/// Which models `profile` needs and whether they are on disk.
pub fn presence(
    root: Option<&Path>,
    profile: &LanguageProfile,
) -> Result<Vec<ModelPresence>, String> {
    let models = pick_models(profile)?;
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
    pub root: Option<PathBuf>,
}

impl EngineLoader for DiskLoader {
    fn load(
        &self,
        profile: &LanguageProfile,
        progress: &dyn Fn(LoadProgress),
    ) -> Result<LoadedEngines, String> {
        let models = pick_models(profile)?;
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

    #[test]
    fn disk_loader_names_every_missing_model() {
        let root = tmp("missing");
        let loader = DiskLoader {
            root: Some(root.clone()),
        };
        let err = loader
            .load(&LanguageProfile::FrEnMixed, &|_| {})
            .err()
            .unwrap();
        assert_eq!(err.lines().count(), 3, "{err}");
        assert!(err.contains("Qwen3-ASR 0.6B"), "{err}");
        assert!(err.contains("Téléchargez-le depuis l'écran « Modèles »"));
        let presence = presence(Some(&root), &LanguageProfile::French).unwrap();
        assert!(presence.iter().all(|p| !p.present && p.problem.is_some()));
        std::fs::remove_dir_all(root).unwrap();
    }
}
