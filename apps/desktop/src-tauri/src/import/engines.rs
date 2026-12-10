//! Models of the file transcription (« Un fichier ou une vidéo »): the same
//! picking rules as the live dictation ([`crate::engines::plan_models`]:
//! chosen configuration, else catalog defaults), keeping only what a batch
//! job needs — the VAD and the final-pass engine — plus, for the French and
//! English profiles, Qwen3-ASR 0.6B behind Parakeet for the anti-drift
//! guard (doc 06 §2.1). Model folders are found by
//! [`crate::engines::locate`]; nothing is downloaded here.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use ta_asr::registry::{EngineOptions, EngineRegistry, EngineRequest};
use ta_core::asr::AsrEngine;
use ta_core::lang::LanguageProfile;
use ta_core::vad::Vad;
use ta_pipeline::{BatchConfig, BatchEngines};

use crate::engines::{
    ModelPick, ModelPresence, ModelRole, french_engine_error, locate, plan_models,
};
use crate::gpu::GpuLive;
use crate::lab::ChosenConfiguration;

/// Engine that re-decodes the segments the anti-drift guard rejects.
pub const GUARD_MODEL: &str = "qwen3-asr-0.6b";

/// What a model is used for in a file transcription.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportPurpose {
    /// Finds the speech (Silero VAD).
    Vad,
    /// Transcribes (engine of the profile).
    Transcription,
    /// Anti-drift guard: optional, the job runs without it.
    Guard,
}

/// The models of a file transcription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlan {
    pub vad: ModelPick,
    pub batch: ModelPick,
    pub guard: Option<ModelPick>,
}

impl ImportPlan {
    pub fn picks(&self) -> Vec<(ImportPurpose, &ModelPick)> {
        let mut v = vec![
            (ImportPurpose::Vad, &self.vad),
            (ImportPurpose::Transcription, &self.batch),
        ];
        if let Some(g) = &self.guard {
            v.push((ImportPurpose::Guard, g));
        }
        v
    }
}

/// French message for a profile without file transcription.
pub fn unsupported_profile(profile: &LanguageProfile) -> Option<String> {
    matches!(profile, LanguageProfile::Other { .. }).then(|| {
        "La transcription de fichiers en « Autre langue » n'est pas encore disponible : choisissez Français, Anglais ou Français + anglais mélangés.".to_owned()
    })
}

/// Models of a file transcription for `profile`.
pub fn plan_import(
    profile: &LanguageProfile,
    chosen: Option<&ChosenConfiguration>,
) -> Result<ImportPlan, String> {
    if let Some(message) = unsupported_profile(profile) {
        return Err(message);
    }
    // The GPU only changes live pass 1 (Kyutai): files run on the CPU.
    let cpu = GpuLive::Unusable(crate::gpu::NO_GPU_BUILD.into());
    let models = plan_models(profile, chosen, &cpu)?;
    let guard = match profile {
        LanguageProfile::French | LanguageProfile::English
            if models.batch.model_id != GUARD_MODEL =>
        {
            let entry = crate::models::catalog()
                .map_err(|e| e.message)?
                .get(GUARD_MODEL)
                .ok_or_else(|| format!("{GUARD_MODEL} absent du catalogue"))?;
            Some(ModelPick {
                role: ModelRole::FinalPass2,
                model_id: entry.id.clone(),
                name: entry.name.clone(),
                replaces: None,
                reason: None,
                gpu: None,
            })
        }
        _ => None,
    };
    Ok(ImportPlan {
        vad: models.vad,
        batch: models.batch,
        guard,
    })
}

/// A model of the plan and whether it is on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportModel {
    #[serde(flatten)]
    pub presence: ModelPresence,
    pub purpose: ImportPurpose,
    /// `false` for the guard: the transcription runs without it.
    pub required: bool,
}

/// Presence on disk of every model of `plan`.
pub fn presence(root: Option<&Path>, plan: &ImportPlan) -> Vec<ImportModel> {
    plan.picks()
        .into_iter()
        .map(|(purpose, pick)| {
            let found = match root {
                Some(r) => locate(r, pick),
                None => Err("Dossier des modèles introuvable.".to_owned()),
            };
            ImportModel {
                presence: ModelPresence {
                    pick: pick.clone(),
                    present: found.is_ok(),
                    path: found
                        .as_ref()
                        .ok()
                        .cloned()
                        .or_else(|| root.map(|r| r.join(&pick.model_id)))
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    problem: found.err(),
                    optional: purpose == ImportPurpose::Guard,
                },
                purpose,
                required: purpose != ImportPurpose::Guard,
            }
        })
        .collect()
}

/// Message listing the missing required models (`None`: all there).
pub fn missing_message(models: &[ImportModel]) -> Option<String> {
    let problems: Vec<&str> = models
        .iter()
        .filter(|m| m.required && !m.presence.present)
        .filter_map(|m| m.presence.problem.as_deref())
        .collect();
    (!problems.is_empty()).then(|| problems.join("\n"))
}

/// A fresh VAD of `plan` (one per audio stream: a batch job consumes its
/// engines; the meeting transcribes two tracks with one ASR engine).
pub fn load_vad(
    root: &Path,
    plan: &ImportPlan,
    profile: &LanguageProfile,
) -> Result<Box<dyn Vad>, String> {
    let dir = locate(root, &plan.vad)?;
    let request = EngineRequest {
        options: EngineOptions::for_profile(profile),
        ..EngineRequest::new(plan.vad.model_id.clone(), dir)
    };
    EngineRegistry
        .create_vad(&request, BatchConfig::vad_config())
        .map_err(|e| french_engine_error(&plan.vad.name, &e))
}

/// The engines loaded for one job, and a French notice when the guard is off.
pub struct LoadedImport {
    pub engines: BatchEngines,
    pub notice: Option<String>,
}

/// Loads the engines of `plan` from `root` (blocking: seconds).
pub fn load(
    root: &Path,
    plan: &ImportPlan,
    profile: &LanguageProfile,
) -> Result<LoadedImport, String> {
    let dir = |pick: &ModelPick| -> Result<PathBuf, String> { locate(root, pick) };
    let request = |pick: &ModelPick, dir: PathBuf| EngineRequest {
        options: EngineOptions::for_profile(profile),
        ..EngineRequest::new(pick.model_id.clone(), dir)
    };
    let reg = EngineRegistry;
    let vad = load_vad(root, plan, profile)?;
    let asr: Arc<dyn AsrEngine> = Arc::from(
        reg.create_batch(&request(&plan.batch, dir(&plan.batch)?))
            .map_err(|e| french_engine_error(&plan.batch.name, &e))?,
    );
    let (fallback, notice) = match &plan.guard {
        None => (None, None),
        Some(g) => match dir(g).and_then(|d| {
            reg.create_batch(&request(g, d))
                .map_err(|e| french_engine_error(&g.name, &e))
        }) {
            Ok(engine) => (Some(Arc::from(engine)), None),
            Err(problem) => {
                eprintln!("import: guard engine unavailable: {problem}");
                (
                    None,
                    Some(format!(
                        "Garde-fou anti-dérive désactivé : le modèle « {} » n'est pas disponible. La transcription se fait quand même.",
                        g.name
                    )),
                )
            }
        },
    };
    Ok(LoadedImport {
        engines: BatchEngines { vad, asr, fallback },
        notice,
    })
}
