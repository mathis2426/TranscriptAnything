//! « Tester mon PC »: hardware detection, calibration (Léger / Équilibré /
//! Qualité) and the persisted choice of configuration. Entirely local.
//!
//! The calibration output is stored and returned as plain JSON
//! (`serde_json::Value`) rather than typed: the front end renders it
//! defensively, and this module keeps working when the calibration adds
//! fields (unavailable tiers with a reason, warnings…).
//!
//! Files written in the application config directory:
//! * `lab-report.json`: last test result ([`LabReport`]);
//! * `model-config.json`: configuration chosen by the user
//!   ([`ChosenConfiguration`]), read by the engines to know which models to
//!   load.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ta_core::lang::LanguageProfile;
use ta_models::calibration::{self, CalibrationError};
use ta_models::{Catalog, HardwareInfo, MemoryBudget};
use tauri::{AppHandle, Manager};

use crate::models;

pub const LAB_REPORT_FILE: &str = "lab-report.json";
pub const MODEL_CONFIG_FILE: &str = "model-config.json";
/// Version of the two files above.
pub const FORMAT_VERSION: u32 = 1;

/// Result of « Tester mon PC ».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabReport {
    pub version: u32,
    /// Unix time (seconds).
    pub tested_at: u64,
    pub profile: LanguageProfile,
    pub models_dir: PathBuf,
    /// `ta_models::HardwareInfo` as JSON.
    pub hardware: Value,
    /// `ta_models::MemoryBudget` as JSON.
    pub budget: Value,
    /// `ta_models::Configuration` list as JSON.
    pub configurations: Vec<Value>,
}

/// One model of the chosen configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChosenModel {
    /// `ta_models::PlanRole` (`live_stt`, `cleaning`, `final_stt`, `summary`).
    pub role: String,
    pub model_id: String,
    #[serde(default)]
    pub model_name: String,
}

/// Configuration chosen by the user (`model-config.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChosenConfiguration {
    pub version: u32,
    /// `light`, `balanced` or `quality`.
    pub tier: String,
    pub profile: LanguageProfile,
    /// Unix time (seconds).
    pub chosen_at: u64,
    /// Models to load, one per role.
    pub models: Vec<ChosenModel>,
    /// The full configuration as proposed (placements, estimates…).
    pub configuration: Value,
}

/// What the screen needs when it opens.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LabState {
    pub report: Option<LabReport>,
    pub chosen: Option<ChosenConfiguration>,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Runs the calibration on `hw` and packs the result.
pub fn build_report(
    hw: &HardwareInfo,
    catalog: &Catalog,
    profile: &LanguageProfile,
    models_dir: &Path,
    tested_at: u64,
) -> Result<LabReport, String> {
    let configurations = calibration::propose(hw, catalog, profile).map_err(|e| {
        if matches!(e, CalibrationError::NoModels) {
            "Aucun modèle du catalogue ne convient à cette langue.".to_owned()
        } else {
            format!("Calibrage impossible : {e}")
        }
    })?;
    Ok(LabReport {
        version: FORMAT_VERSION,
        tested_at,
        profile: profile.clone(),
        models_dir: models_dir.to_path_buf(),
        hardware: to_json(hw)?,
        budget: to_json(&MemoryBudget::from_hardware(hw))?,
        configurations: configurations
            .iter()
            .map(to_json)
            .collect::<Result<_, _>>()?,
    })
}

fn to_json<T: Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

/// Picks the configuration of `tier` in `report`. Refuses a configuration
/// the calibration marked as unavailable (`"available": false`).
pub fn choose(
    report: &LabReport,
    tier: &str,
    chosen_at: u64,
) -> Result<ChosenConfiguration, String> {
    let config = report
        .configurations
        .iter()
        .find(|c| c.get("tier").and_then(Value::as_str) == Some(tier))
        .ok_or_else(|| format!("Configuration « {tier} » introuvable : relancez le test."))?;
    if config.get("available").and_then(Value::as_bool) == Some(false) {
        let reason = config
            .get("unavailable_reason")
            .and_then(Value::as_str)
            .unwrap_or("elle ne tient pas sur ce PC");
        return Err(format!("Cette configuration est indisponible : {reason}"));
    }
    let models = config
        .get("choices")
        .and_then(Value::as_array)
        .map(|choices| {
            choices
                .iter()
                .filter_map(|c| serde_json::from_value::<ChosenModel>(c.clone()).ok())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if models.is_empty() {
        return Err("Cette configuration ne contient aucun modèle.".to_owned());
    }
    Ok(ChosenConfiguration {
        version: FORMAT_VERSION,
        tier: tier.to_owned(),
        profile: report.profile.clone(),
        chosen_at,
        models,
        configuration: config.clone(),
    })
}

/// Writes `value` as pretty JSON through a temporary file (no half-written
/// file if the app stops meanwhile).
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Reads a JSON file: `None` when it is missing or unreadable (an old or
/// damaged file must not block the screen; it is replaced at the next save).
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("lab: ignoring {}: {e}", path.display());
            None
        }
    }
}

/// Loads both files from `dir`.
pub fn load_state(dir: &Path) -> LabState {
    LabState {
        report: read_json(&dir.join(LAB_REPORT_FILE)),
        chosen: read_json(&dir.join(MODEL_CONFIG_FILE)),
    }
}

fn config_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map_err(|e| format!("Dossier de configuration introuvable : {e}"))
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// Last test result and chosen configuration, if any.
#[tauri::command]
pub async fn lab_state(app: AppHandle) -> Result<LabState, String> {
    let dir = config_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || load_state(&dir))
        .await
        .map_err(|e| e.to_string())
}

/// « Tester mon PC »: detects the hardware, proposes the three
/// configurations for `profile`, saves and returns the result.
#[tauri::command]
pub async fn lab_test_pc(app: AppHandle, profile: LanguageProfile) -> Result<LabReport, String> {
    let dir = config_dir(&app)?;
    let models_dir = models::models_dir(&app).map_err(|e| e.message)?.path;
    let catalog = models::catalog().map_err(|e| e.message)?;
    tauri::async_runtime::spawn_blocking(move || {
        let hw = HardwareInfo::detect(Some(&models_dir));
        let report = build_report(&hw, catalog, &profile, &models_dir, unix_now())?;
        if let Err(e) = write_json(&dir.join(LAB_REPORT_FILE), &report) {
            // The result is still shown; only the restart loses it.
            eprintln!("lab: cannot save the report: {e}");
        }
        Ok(report)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// « Choisir cette configuration »: saves the configuration of `tier` from
/// the last test in `model-config.json`.
#[tauri::command]
pub async fn lab_choose_configuration(
    app: AppHandle,
    tier: String,
) -> Result<ChosenConfiguration, String> {
    let dir = config_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let report: LabReport = read_json(&dir.join(LAB_REPORT_FILE))
            .ok_or_else(|| "Lancez d'abord « Tester mon PC ».".to_owned())?;
        let chosen = choose(&report, &tier, unix_now())?;
        write_json(&dir.join(MODEL_CONFIG_FILE), &chosen)
            .map_err(|e| format!("Impossible d'enregistrer le choix : {e}"))?;
        Ok(chosen)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(name: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ta-desktop-lab-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn report(vram: Option<u64>, ram: u64, profile: LanguageProfile) -> LabReport {
        let hw = HardwareInfo::synthetic(vram, ram);
        build_report(
            &hw,
            models::catalog().unwrap(),
            &profile,
            Path::new("/models"),
            1_700_000_000,
        )
        .expect("report")
    }

    #[test]
    fn report_contains_hardware_and_three_tiers() {
        let r = report(Some(8192), 16384, LanguageProfile::FrEnMixed);
        assert_eq!(r.version, FORMAT_VERSION);
        assert_eq!(r.hardware["ram_total_mb"], 16384);
        assert_eq!(r.hardware["gpus"][0]["vram_total_mb"], 8192);
        assert!(r.budget["vram_mb"].as_u64().unwrap() > 0);
        let tiers: Vec<&str> = r
            .configurations
            .iter()
            .filter_map(|c| c["tier"].as_str())
            .collect();
        assert_eq!(tiers, ["light", "balanced", "quality"]);
        // The front end relies on these fields (optional ones aside).
        for c in &r.configurations {
            assert!(c["choices"].is_array());
            assert!(c["estimate"]["quality"].is_u64());
            assert!(c["recommended"].is_boolean());
        }
    }

    #[test]
    fn choosing_persists_the_models_of_the_tier() {
        let dir = temp_dir("choose");
        let r = report(Some(6144), 16384, LanguageProfile::FrEnMixed);
        write_json(&dir.join(LAB_REPORT_FILE), &r).unwrap();

        let chosen = choose(&r, "balanced", 42).unwrap();
        assert_eq!(chosen.tier, "balanced");
        assert_eq!(chosen.chosen_at, 42);
        assert_eq!(chosen.models.len(), 4);
        assert!(chosen.models.iter().any(|m| m.role == "live_stt"));
        assert!(chosen.models.iter().all(|m| !m.model_id.is_empty()));
        write_json(&dir.join(MODEL_CONFIG_FILE), &chosen).unwrap();

        let state = load_state(&dir);
        assert_eq!(state.report.as_ref(), Some(&r));
        assert_eq!(state.chosen.as_ref(), Some(&chosen));
        // No temporary file left behind.
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn unknown_or_unavailable_tiers_are_refused() {
        let mut r = report(None, 8192, LanguageProfile::French);
        assert!(choose(&r, "ultra", 0).is_err());
        r.configurations[2]["available"] = Value::Bool(false);
        r.configurations[2]["unavailable_reason"] = "pas assez de mémoire vive".into();
        let err = choose(&r, "quality", 0).unwrap_err();
        assert!(err.contains("pas assez de mémoire vive"), "{err}");
        // Balanced is always available.
        assert!(choose(&r, "balanced", 0).is_ok());
    }

    #[test]
    fn real_unavailable_tier_on_a_6gb_gpu() {
        // Reference PC (6 GB GPU, 16 GB RAM): Qualité collapses into Équilibré.
        let r = report(Some(6144), 16384, LanguageProfile::FrEnMixed);
        let quality = r
            .configurations
            .iter()
            .find(|c| c["tier"] == "quality")
            .unwrap();
        if quality["available"] == false {
            let err = choose(&r, "quality", 0).unwrap_err();
            assert!(err.contains("indisponible"), "{err}");
        }
        assert!(choose(&r, "balanced", 0).is_ok());
    }

    #[test]
    fn profile_without_live_keeps_only_the_summary() {
        let r = report(
            Some(8192),
            16384,
            LanguageProfile::Other {
                lang: Some("de".into()),
            },
        );
        let chosen = choose(&r, "balanced", 0).unwrap();
        assert_eq!(chosen.models.len(), 1);
        assert_eq!(chosen.models[0].role, "summary");
    }

    #[test]
    fn missing_or_damaged_files_read_as_none() {
        let dir = temp_dir("damaged");
        assert_eq!(
            load_state(&dir),
            LabState {
                report: None,
                chosen: None
            }
        );
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(MODEL_CONFIG_FILE), "{ not json").unwrap();
        assert!(load_state(&dir).chosen.is_none());
    }
}
