//! Typed view of `models/catalog.json` (schema: `models/catalog.schema.json`).
//!
//! The licence register behind every entry lives in `docs/licences.md`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ta_core::lang::LanguageProfile;

/// Catalog format version understood by this crate.
pub const SUPPORTED_CATALOG_VERSION: u32 = 1;

/// Errors raised while loading or validating the catalog.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error("cannot read catalog {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid catalog JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported catalog version {found} (expected {SUPPORTED_CATALOG_VERSION})")]
    UnsupportedVersion { found: u32 },
    #[error("duplicate model id `{0}`")]
    DuplicateId(String),
    #[error("model `{0}` is a default but is not cleared for commercial use")]
    NonCommercialDefault(String),
    #[error("model `{0}` is pinned but lacks a revision, files or checksums")]
    IncompletePin(String),
}

/// What a model does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    AsrStreaming,
    AsrBatch,
    Vad,
    DiarizationSegmentation,
    SpeakerEmbedding,
    Llm,
}

/// Inference runtime that loads the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    SherpaOnnx,
    WhisperCpp,
    TranscribeCpp,
    Candle,
    LlamaCpp,
}

/// Hardware acceleration backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Accel {
    Cpu,
    Metal,
    Cuda,
    Vulkan,
}

/// Flat version of [`LanguageProfile`] used as a catalog key (the `kind` tag
/// of its JSON form, without the `lang` payload of `Other`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileKind {
    FrEnMixed,
    French,
    English,
    Other,
}

impl From<&LanguageProfile> for ProfileKind {
    fn from(profile: &LanguageProfile) -> Self {
        match profile {
            LanguageProfile::FrEnMixed => ProfileKind::FrEnMixed,
            LanguageProfile::French => ProfileKind::French,
            LanguageProfile::English => ProfileKind::English,
            LanguageProfile::Other { .. } => ProfileKind::Other,
        }
    }
}

/// Pipeline role a model can fill (doc 06 §2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Live provisional pass (streaming).
    LivePass1,
    /// Final pass on a finished utterance.
    FinalPass2,
    /// Offline transcription of files.
    Batch,
    Vad,
    Diarization,
    /// LLM cleaning (span edits).
    Cleaning,
    /// LLM summary, chapters, actions.
    Summary,
}

/// Selection status of a catalog entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelStatus {
    Candidate,
    Default,
    /// Kept for traceability (e.g. non-commercial licence); never offered.
    Rejected,
}

/// One downloadable file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelFile {
    pub path: String,
    pub sha256: Option<String>,
    pub size_bytes: Option<u64>,
}

/// Where the model files come from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSource {
    pub hf_repo: Option<String>,
    /// Base URL when not hosted on Hugging Face (e.g. a GitHub release).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub revision: Option<String>,
    pub files: Vec<ModelFile>,
}

/// Indicative hardware requirements.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requirements {
    pub min_ram_gb: u32,
    pub recommended_accel: Vec<Accel>,
}

/// One catalog entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelEntry {
    pub id: String,
    pub name: String,
    pub kind: ModelKind,
    /// `None` when no runtime is planned (rejected / benchmark-only models).
    pub runtime: Option<Runtime>,
    /// ISO 639-1 codes; `"*"` means "and many other languages".
    pub languages: Vec<String>,
    /// `None` for language-agnostic models (VAD, diarization).
    pub code_switching: Option<bool>,
    pub license: String,
    pub commercial_use: bool,
    /// Text to display in the About screen.
    pub attribution: Option<String>,
    pub gated: bool,
    pub redistributable: bool,
    /// `false` while the licence is not confirmed on the primary source.
    pub license_verified: bool,
    pub source: ModelSource,
    /// `true` once revision, sha256 and sizes are frozen (spike S1).
    pub pinned: bool,
    pub requirements: Requirements,
    pub profiles: Vec<ProfileKind>,
    pub roles: Vec<Role>,
    pub status: ModelStatus,
    pub notes: String,
}

impl ModelEntry {
    /// Whether the model handles `code` (ISO 639-1), explicitly or via `"*"`.
    pub fn supports_language(&self, code: &str) -> bool {
        self.languages.iter().any(|l| l == code || l == "*")
    }

    /// Whether the model is usable under `profile`. For `Other { lang: Some(_) }`
    /// the requested language must also be supported.
    pub fn serves_profile(&self, profile: &LanguageProfile) -> bool {
        if !self.profiles.contains(&ProfileKind::from(profile)) {
            return false;
        }
        match profile {
            LanguageProfile::Other { lang: Some(code) } => self.supports_language(code),
            _ => true,
        }
    }

    fn is_fully_pinned(&self) -> bool {
        self.source.revision.is_some()
            && !self.source.files.is_empty()
            && self
                .source
                .files
                .iter()
                .all(|f| f.sha256.is_some() && f.size_bytes.is_some())
    }
}

/// The model catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    pub version: u32,
    pub models: Vec<ModelEntry>,
}

impl Catalog {
    /// Reads, parses and validates a catalog file.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, CatalogError> {
        let path = path.as_ref();
        let text = fs::read_to_string(path).map_err(|source| CatalogError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_json(&text)
    }

    /// Parses and validates a catalog from its JSON text.
    pub fn from_json(text: &str) -> Result<Self, CatalogError> {
        let catalog: Catalog = serde_json::from_str(text)?;
        catalog.validate()?;
        Ok(catalog)
    }

    /// Checks invariants the JSON schema cannot express (unique ids) plus the
    /// licence and pinning rules.
    pub fn validate(&self) -> Result<(), CatalogError> {
        if self.version != SUPPORTED_CATALOG_VERSION {
            return Err(CatalogError::UnsupportedVersion {
                found: self.version,
            });
        }
        let mut seen = HashSet::new();
        for entry in &self.models {
            if !seen.insert(entry.id.as_str()) {
                return Err(CatalogError::DuplicateId(entry.id.clone()));
            }
            if entry.status == ModelStatus::Default && !entry.commercial_use {
                return Err(CatalogError::NonCommercialDefault(entry.id.clone()));
            }
            if entry.pinned && !entry.is_fully_pinned() {
                return Err(CatalogError::IncompletePin(entry.id.clone()));
            }
        }
        Ok(())
    }

    /// Looks a model up by id.
    pub fn get(&self, id: &str) -> Option<&ModelEntry> {
        self.models.iter().find(|m| m.id == id)
    }

    /// Non-rejected models that fill `role` under `profile`, defaults first
    /// (catalog order is kept within each group).
    pub fn for_profile(&self, profile: &LanguageProfile, role: Role) -> Vec<&ModelEntry> {
        let mut found: Vec<&ModelEntry> = self
            .models
            .iter()
            .filter(|m| m.status != ModelStatus::Rejected)
            .filter(|m| m.roles.contains(&role) && m.serves_profile(profile))
            .collect();
        found.sort_by_key(|m| m.status != ModelStatus::Default);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/catalog.json")
    }

    fn real_catalog() -> Catalog {
        Catalog::load(catalog_path()).expect("models/catalog.json must load and validate")
    }

    fn all_profiles() -> Vec<LanguageProfile> {
        vec![
            LanguageProfile::FrEnMixed,
            LanguageProfile::French,
            LanguageProfile::English,
            LanguageProfile::Other { lang: None },
            LanguageProfile::Other {
                lang: Some("de".into()),
            },
        ]
    }

    #[test]
    fn real_catalog_loads() {
        let catalog = real_catalog();
        assert_eq!(catalog.version, SUPPORTED_CATALOG_VERSION);
        assert!(!catalog.models.is_empty());
    }

    #[test]
    fn ids_are_unique() {
        let catalog = real_catalog();
        let mut seen = HashSet::new();
        for m in &catalog.models {
            assert!(seen.insert(&m.id), "duplicate id {}", m.id);
        }
    }

    #[test]
    fn live_profiles_have_pass1_and_pass2_candidates() {
        let catalog = real_catalog();
        for profile in all_profiles().iter().filter(|p| p.supports_live()) {
            for role in [Role::LivePass1, Role::FinalPass2] {
                assert!(
                    !catalog.for_profile(profile, role).is_empty(),
                    "no {role:?} model for profile {profile:?}"
                );
            }
        }
    }

    #[test]
    fn every_profile_has_vad_diarization_and_llm() {
        let catalog = real_catalog();
        for profile in all_profiles() {
            for role in [Role::Vad, Role::Diarization, Role::Cleaning, Role::Summary] {
                assert!(
                    !catalog.for_profile(&profile, role).is_empty(),
                    "no {role:?} model for profile {profile:?}"
                );
            }
        }
    }

    #[test]
    fn non_live_profile_has_batch_engine() {
        let catalog = real_catalog();
        let profile = LanguageProfile::Other {
            lang: Some("de".into()),
        };
        let batch = catalog.for_profile(&profile, Role::Batch);
        assert_eq!(
            batch.first().map(|m| m.id.as_str()),
            Some("whisper-large-v3-turbo")
        );
    }

    #[test]
    fn no_default_is_non_commercial() {
        let catalog = real_catalog();
        for m in &catalog.models {
            if m.status == ModelStatus::Default {
                assert!(m.commercial_use, "default model {} is non-commercial", m.id);
            }
        }
    }

    #[test]
    fn non_commercial_models_are_rejected() {
        let catalog = real_catalog();
        for m in catalog.models.iter().filter(|m| !m.commercial_use) {
            assert_eq!(m.status, ModelStatus::Rejected, "{} must be rejected", m.id);
        }
    }

    #[test]
    fn every_entry_has_attribution_or_needs_none() {
        let catalog = real_catalog();
        for m in &catalog.models {
            let needs_attribution = m.license.starts_with("CC-BY")
                || m.license == "MIT"
                || m.license == "Apache-2.0"
                || m.license.starts_with("OpenMDW");
            if needs_attribution {
                assert!(m.attribution.is_some(), "{} needs an attribution", m.id);
            }
        }
    }

    #[test]
    fn unpinned_entries_have_no_partial_hashes() {
        let catalog = real_catalog();
        for m in catalog.models.iter().filter(|m| !m.pinned) {
            assert!(
                m.source.revision.is_none(),
                "{}: revision set but not pinned",
                m.id
            );
        }
    }

    #[test]
    fn rejected_models_are_never_proposed() {
        let catalog = real_catalog();
        for profile in all_profiles() {
            for role in [Role::Diarization, Role::Batch, Role::LivePass1] {
                assert!(
                    catalog
                        .for_profile(&profile, role)
                        .iter()
                        .all(|m| m.status != ModelStatus::Rejected)
                );
            }
        }
    }

    #[test]
    fn defaults_come_first() {
        let catalog = real_catalog();
        let finals = catalog.for_profile(&LanguageProfile::French, Role::FinalPass2);
        assert_eq!(finals.first().map(|m| m.status), Some(ModelStatus::Default));
    }

    #[test]
    fn validation_rejects_duplicates_and_non_commercial_defaults() {
        let mut catalog = real_catalog();
        let mut dup = catalog.models[0].clone();
        catalog.models.push(dup.clone());
        assert!(matches!(
            catalog.validate(),
            Err(CatalogError::DuplicateId(_))
        ));

        catalog.models.pop();
        dup.id = "nc-default".into();
        dup.status = ModelStatus::Default;
        dup.commercial_use = false;
        catalog.models.push(dup);
        assert!(matches!(
            catalog.validate(),
            Err(CatalogError::NonCommercialDefault(_))
        ));
    }

    #[test]
    fn profile_kind_matches_language_profile_json_tag() {
        for profile in all_profiles() {
            let tag = serde_json::to_value(&profile).unwrap()["kind"].clone();
            let kind = serde_json::to_value(ProfileKind::from(&profile)).unwrap();
            assert_eq!(tag, kind);
        }
    }

    #[test]
    fn load_reports_missing_file() {
        let err = Catalog::load("/nonexistent/catalog.json").unwrap_err();
        assert!(matches!(err, CatalogError::Io { .. }));
    }
}
