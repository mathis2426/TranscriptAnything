//! Local LLM of the live cleaning (pass 3b, ADR-006 / ADR-014): the
//! llama-server runtime and the cleaning model of the chosen configuration.
//!
//! * The runtime is the pinned official llama.cpp release
//!   ([`ta_llm::runtime`]). It is not shipped with the app: the « Modèles »
//!   screen lists it as one more row ([`RUNTIME_ID`], « Moteur d'IA locale
//!   (llama.cpp) »), downloaded on the user's click like a model, into
//!   `<models_dir>/llama-server/`. The download goes through the same
//!   verified downloader (host allow-list, resume, archive extraction).
//! * The cleaning model is the `cleaning` model of `model-config.json` (a
//!   catalog GGUF, also downloaded from the « Modèles » screen) with the
//!   placement the calibration planned for the live phase.
//! * [`start_cleaning`] starts llama-server on 127.0.0.1 (random port, random
//!   API key) when the live engines load; dropping the returned
//!   [`CleaningEngine`] stops it (Job Object / PDEATHSIG if the app dies).
//!
//! Nothing here reaches the network: the server only listens on loopback
//! and the client refuses any other host.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use ta_core::llm::{LlmClient, LlmRequest, Message};
use ta_core::placement::{LaunchPlacement, Placement};
use ta_llm::runtime::{self, LLAMA_CPP_TAG, RuntimeVariant};
use ta_llm::{LlamaServer, LlamaServerConfig, OpenAiCompatClient};
use ta_models::{Catalog, ModelEntry, ModelState, ModelStore};

/// Catalog-like id of the runtime (folder under the models directory).
pub const RUNTIME_ID: &str = "llama-server";
/// Name of the runtime row in the « Modèles » screen.
pub const RUNTIME_NAME: &str = "Moteur d'IA locale (llama.cpp)";

/// Context of the cleaning server: the system prompt (≈ 1 k tokens), a
/// two-sentence window and the answer fit with room to spare. Small, so the
/// KV cache stays small in VRAM next to the speech models.
const CLEANING_CTX: u32 = 4096;
/// Budget of one cleaning request: past it the utterance keeps the rules.
const CLEANING_TIMEOUT: Duration = Duration::from_secs(20);
/// Loading a 1-3 GB model from disk, CUDA/Vulkan initialisation included.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(120);

/// llama-server build of this app.
pub fn runtime_variant() -> Option<RuntimeVariant> {
    RuntimeVariant::current(crate::gpu::BuildGpu::current().cuda)
}

/// Folder of the running executable (where the GPU installer puts the CUDA
/// runtime DLLs).
fn app_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

/// The runtime as a catalog entry, so the « Modèles » screen and the
/// downloader handle it like a model. Pure: `need_cudart` says whether the
/// CUDA runtime DLLs must be downloaded too.
pub fn runtime_entry_for(variant: RuntimeVariant, tag: &str, need_cudart: bool) -> ModelEntry {
    let assets = runtime::assets(variant, tag, need_cudart);
    let pinned = assets.iter().all(|a| a.sha256.is_some());
    let est_mb: u64 = assets.iter().map(|a| a.est_mb).sum();
    let files: Vec<serde_json::Value> = assets
        .iter()
        .map(|a| {
            serde_json::json!({
                "path": a.file,
                "sha256": a.sha256,
                "size_bytes": null,
            })
        })
        .collect();
    let json = serde_json::json!({
        "id": RUNTIME_ID,
        "name": RUNTIME_NAME,
        "kind": "llm",
        "runtime": "llama_cpp",
        "languages": ["*"],
        "code_switching": null,
        "license": "MIT",
        "commercial_use": true,
        "attribution": format!(
            "llama.cpp {tag} (ggml-org, MIT) — {}{}",
            variant.label(),
            if need_cudart {
                " ; bibliothèques CUDA 12 de NVIDIA (redistribuables, CUDA EULA)"
            } else {
                ""
            }
        ),
        "gated": false,
        "redistributable": true,
        "license_verified": true,
        "source": {
            "hf_repo": null,
            "url": runtime::release_base(tag),
            "revision": tag,
            "files": files,
        },
        "pinned": pinned,
        "requirements": {
            "min_ram_gb": 1,
            "recommended_accel": ["cpu"],
            "est_size_mb": est_mb,
        },
        "profiles": ["fr_en_mixed", "french", "english", "other"],
        "roles": [],
        "status": "default",
        "notes": "Moteur llama-server téléchargé depuis la publication officielle de llama.cpp, pour le nettoyage par IA locale.",
    });
    serde_json::from_value(json).expect("the runtime entry matches the catalog schema")
}

/// The runtime entry of this build, `None` where llama.cpp publishes no
/// build for the platform.
pub fn runtime_entry() -> Option<&'static ModelEntry> {
    static ENTRY: OnceLock<Option<ModelEntry>> = OnceLock::new();
    ENTRY
        .get_or_init(|| {
            let variant = runtime_variant()?;
            let need_cudart = variant == RuntimeVariant::WindowsCuda12
                && !app_dir().is_some_and(|d| runtime::has_cuda12_runtime(&d));
            Some(runtime_entry_for(variant, LLAMA_CPP_TAG, need_cudart))
        })
        .as_ref()
}

/// The llama-server executable when the runtime is fully installed.
pub fn locate_runtime(root: &Path, entry: &ModelEntry) -> Result<PathBuf, String> {
    let store = ModelStore::new(root);
    match store.state(entry) {
        Ok(ModelState::Present { .. }) => {}
        Ok(ModelState::Corrupt { reason }) => {
            return Err(format!(
                "Le moteur d'IA locale (llama.cpp) est endommagé ({reason}) : supprimez-le puis téléchargez-le à nouveau depuis l'écran « Modèles »."
            ));
        }
        _ => {
            return Err(
                "Le moteur d'IA locale (llama.cpp) n'est pas téléchargé : écran « Modèles », ligne « Moteur d'IA locale (llama.cpp) »."
                    .into(),
            );
        }
    }
    runtime::find_server(&root.join(&entry.id)).ok_or_else(|| {
        format!(
            "{} introuvable dans {} : téléchargez à nouveau le moteur d'IA locale depuis l'écran « Modèles ».",
            runtime::server_exe_name(),
            root.join(&entry.id).display()
        )
    })
}

/// The GGUF file of a catalog LLM when it is fully downloaded.
pub fn locate_gguf(root: &Path, entry: &ModelEntry) -> Result<PathBuf, String> {
    let file = entry
        .source
        .files
        .iter()
        .find(|f| f.path.to_lowercase().ends_with(".gguf"))
        .ok_or_else(|| format!("« {} » n'a pas de fichier GGUF au catalogue.", entry.name))?;
    match ModelStore::new(root).state(entry) {
        Ok(ModelState::Present { .. }) => Ok(root.join(&entry.id).join(&file.path)),
        Ok(ModelState::Corrupt { reason }) => Err(format!(
            "Le modèle « {} » est endommagé ({reason}) : supprimez-le puis téléchargez-le à nouveau depuis l'écran « Modèles ».",
            entry.name
        )),
        _ => Err(format!(
            "Le modèle « {} » ({}) n'est pas téléchargé : écran « Modèles ».",
            entry.name, entry.id
        )),
    }
}

/// Default cleaning model without a chosen configuration: the smallest
/// llama.cpp model of the catalog that can clean for `profile` (live
/// cleaning must stay under a second).
pub fn default_cleaning_model<'a>(
    catalog: &'a Catalog,
    profile: &ta_core::lang::LanguageProfile,
) -> Option<&'a ModelEntry> {
    catalog
        .for_profile(profile, ta_models::Role::Cleaning)
        .into_iter()
        .filter(|m| m.runtime == Some(ta_models::Runtime::LlamaCpp))
        .min_by_key(|m| m.size_mb().unwrap_or(u64::MAX))
}

/// Live-phase placement the calibration planned for the cleaning model,
/// from the `configuration` of `model-config.json`. `Ok(None)`: no plan
/// (CPU is used). `Err`: the plan says the model does not fit.
pub fn planned_placement(
    configuration: &serde_json::Value,
    model_id: &str,
) -> Result<Option<LaunchPlacement>, String> {
    planned_placement_for(configuration, model_id, ta_models::PlanRole::Cleaning)
}

/// [`planned_placement`] for any role of the plan (`Summary`: the
/// post-meeting phase, when the speech models are unloaded).
pub fn planned_placement_for(
    configuration: &serde_json::Value,
    model_id: &str,
    role: ta_models::PlanRole,
) -> Result<Option<LaunchPlacement>, String> {
    let Ok(config) = serde_json::from_value::<ta_models::Configuration>(configuration.clone())
    else {
        return Ok(None);
    };
    let Some(planned) = config.plan.get(role).filter(|p| p.id == model_id) else {
        return Ok(None);
    };
    planned.placement.to_launch().map(Some).ok_or_else(|| {
        let when = match role {
            ta_models::PlanRole::Summary => "pour un résumé",
            _ => "pendant la dictée",
        };
        format!(
            "le calibrage indique que « {} » ne tient pas en mémoire {when}",
            planned.name
        )
    })
}

/// Short French label of a placement for the UI.
pub fn placement_label(placement: &LaunchPlacement, variant: Option<RuntimeVariant>) -> String {
    let gpu = variant.is_some_and(RuntimeVariant::has_gpu_backend);
    match placement.placement {
        Placement::Gpu if gpu => "carte graphique".into(),
        Placement::Hybrid { gpu_layers } if gpu => {
            format!("carte graphique ({gpu_layers} couches) + mémoire vive")
        }
        Placement::CpuMmap => "processeur (lecture depuis le disque)".into(),
        _ => "processeur".into(),
    }
}

/// State of the cleaning pass, shown by the Dictation screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CleaningStatus {
    /// The local LLM runs: rules + LLM span deletions.
    Llm {
        model: String,
        /// Where it runs (« carte graphique », « processeur »).
        placement: String,
    },
    /// Rules only (fillers, stutters, "efface ça"); French reason, and
    /// whether a download would fix it.
    RulesOnly { reason: String, missing: bool },
}

impl CleaningStatus {
    pub fn rules(reason: impl Into<String>, missing: bool) -> Self {
        CleaningStatus::RulesOnly {
            reason: reason.into(),
            missing,
        }
    }
}

/// The cleaning LLM of loaded engines. Dropping it stops llama-server.
pub struct CleaningEngine {
    pub llm: Option<Arc<dyn LlmClient>>,
    pub status: CleaningStatus,
    server: Option<Mutex<LlamaServer>>,
}

impl std::fmt::Debug for CleaningEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CleaningEngine")
            .field("status", &self.status)
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

impl CleaningEngine {
    /// Rules only.
    pub fn rules_only(status: CleaningStatus) -> Self {
        Self {
            llm: None,
            status,
            server: None,
        }
    }

    /// An LLM client not owned by a server (tests).
    #[cfg(test)]
    pub fn with_client(llm: Arc<dyn LlmClient>, status: CleaningStatus) -> Self {
        Self {
            llm: Some(llm),
            status,
            server: None,
        }
    }
}

/// What [`start_cleaning`] needs.
#[derive(Debug, Clone)]
pub struct CleaningLaunch {
    pub server: PathBuf,
    pub model: PathBuf,
    pub model_name: String,
    pub placement: LaunchPlacement,
    pub variant: Option<RuntimeVariant>,
}

/// `PATH` for llama-server: the app folder first, so `ggml-cuda.dll` finds
/// the CUDA runtime DLLs the GPU installer put there.
fn child_path(app_dir: Option<&Path>) -> Option<OsString> {
    let dir = app_dir.filter(|d| runtime::has_cuda12_runtime(d))?;
    let mut paths = vec![dir.to_path_buf()];
    if let Some(current) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&current));
    }
    std::env::join_paths(paths).ok()
}

/// Server configuration of the cleaning model (pure).
pub fn server_config(launch: &CleaningLaunch) -> LlamaServerConfig {
    let mut cfg = LlamaServerConfig::new(&launch.server, &launch.model, launch.placement.placement);
    cfg.moe = launch.placement.moe;
    cfg.ctx_size = CLEANING_CTX;
    cfg.parallel = 1;
    cfg.alias = "cleaning".into();
    cfg.startup_timeout = STARTUP_TIMEOUT;
    if let Some(path) = child_path(app_dir().as_deref()) {
        cfg.env.push(("PATH".into(), path));
    }
    cfg
}

/// Marks the extracted executable as runnable (archives do not keep modes).
#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let mut perms = meta.permissions();
    if perms.mode() & 0o111 == 0 {
        perms.set_mode(perms.mode() | 0o755);
        std::fs::set_permissions(path, perms).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// One cleaning request on a tiny utterance: loads the system prompt in the
/// server's KV cache (the first real dictation is then fast) and checks the
/// model answers.
fn warm_up(llm: &dyn LlmClient) -> ta_core::Result<String> {
    let words = ["euh", "on", "se", "voit", "lundi", "non", "pardon", "mardi"];
    llm.complete(&LlmRequest {
        messages: vec![
            Message::system(ta_llm::clean::prompt::CLEAN_SYSTEM_PROMPT),
            Message::user(ta_llm::clean::prompt::clean_user_message(&words, &[])),
        ],
        json_schema: Some(ta_llm::clean::prompt::clean_schema(words.len(), false)),
        temperature: 0.0,
        max_tokens: 128,
    })
}

/// Starts llama-server with the cleaning model and checks it answers.
/// Blocking (seconds: the model is read from disk).
pub fn start_cleaning(launch: &CleaningLaunch) -> Result<CleaningEngine, String> {
    make_executable(&launch.server)
        .map_err(|e| format!("Moteur d'IA locale non exécutable ({e})."))?;
    let server = LlamaServer::start(&server_config(launch)).map_err(|e| {
        let detail = e.to_string();
        let first = detail.lines().next().unwrap_or_default().to_owned();
        eprintln!("llm: llama-server failed to start: {detail}");
        format!("le moteur d'IA locale n'a pas démarré ({first})")
    })?;
    let mut config = server.client_config();
    config.request_timeout = CLEANING_TIMEOUT;
    let client = OpenAiCompatClient::new(config).map_err(|e| e.to_string())?;
    let llm: Arc<dyn LlmClient> = Arc::new(client);
    warm_up(llm.as_ref()).map_err(|e| {
        eprintln!("llm: warm-up request failed: {e}");
        format!("le modèle « {} » ne répond pas ({e})", launch.model_name)
    })?;
    eprintln!(
        "llm: cleaning model ready on port {} in {:.1} s",
        server.port(),
        server.startup_time().as_secs_f64()
    );
    Ok(CleaningEngine {
        llm: Some(llm),
        status: CleaningStatus::Llm {
            model: launch.model_name.clone(),
            placement: placement_label(&launch.placement, launch.variant),
        },
        server: Some(Mutex::new(server)),
    })
}

/// Context of the summary server, in tokens. One map-reduce block is at
/// most 12 000 characters (≈ 3 500 tokens of French, see
/// [`crate::summary::summary_options`]), plus ≈ 500 tokens of instructions
/// and a 1 024-token answer; a corrective retry adds the bad answer. 8 k
/// leaves room for that, and its KV cache stays small next to a 2B-9B
/// model on a 6 GB GPU.
pub const SUMMARY_CTX: u32 = 8192;
/// Budget of one summary request (a block of 10 minutes on a CPU).
const SUMMARY_TIMEOUT: Duration = Duration::from_secs(600);

/// Server configuration of the summary model (pure).
pub fn summary_server_config(launch: &CleaningLaunch) -> LlamaServerConfig {
    let mut cfg = server_config(launch);
    cfg.ctx_size = SUMMARY_CTX;
    cfg.alias = "summary".into();
    cfg
}

/// llama-server running the summary model, for one summary. Dropping it,
/// or [`SummaryEngine::stop`], stops the server.
pub struct SummaryEngine {
    llm: Arc<dyn LlmClient>,
    server: Mutex<Option<LlamaServer>>,
}

impl SummaryEngine {
    pub fn client(&self) -> Arc<dyn LlmClient> {
        Arc::clone(&self.llm)
    }

    /// Stops the server now (a request in flight then fails at once).
    pub fn stop(&self) {
        let server = self.server.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(mut server) = server {
            server.shutdown(Duration::from_secs(2));
        }
    }
}

/// Starts llama-server with the summary model. Blocking (the model is read
/// from disk: seconds to a minute).
pub fn start_summary(launch: &CleaningLaunch) -> Result<SummaryEngine, String> {
    make_executable(&launch.server)
        .map_err(|e| format!("Moteur d'IA locale non exécutable ({e})."))?;
    let server = LlamaServer::start(&summary_server_config(launch)).map_err(|e| {
        let detail = e.to_string();
        let first = detail.lines().next().unwrap_or_default().to_owned();
        eprintln!("llm: summary llama-server failed to start: {detail}");
        format!("le moteur d'IA locale n'a pas démarré ({first})")
    })?;
    let mut config = server.client_config();
    config.request_timeout = SUMMARY_TIMEOUT;
    let client = OpenAiCompatClient::new(config).map_err(|e| e.to_string())?;
    eprintln!(
        "llm: summary model ready on port {} in {:.1} s",
        server.port(),
        server.startup_time().as_secs_f64()
    );
    Ok(SummaryEngine {
        llm: Arc::new(client),
        server: Mutex::new(Some(server)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ta_core::placement::MoeOffload;
    use ta_models::HostPolicy;
    use ta_models::download::{Downloader, DownloaderConfig};

    fn all_variants() -> [RuntimeVariant; 5] {
        [
            RuntimeVariant::WindowsCuda12,
            RuntimeVariant::WindowsVulkan,
            RuntimeVariant::LinuxX64,
            RuntimeVariant::MacArm64,
            RuntimeVariant::MacX64,
        ]
    }

    #[test]
    fn runtime_urls_are_allowed_by_the_download_policy() {
        let policy = HostPolicy::official();
        let downloader = Downloader::new(DownloaderConfig::default());
        for variant in all_variants() {
            for cudart in [false, true] {
                let entry = runtime_entry_for(variant, LLAMA_CPP_TAG, cudart);
                assert_eq!(entry.id, RUNTIME_ID);
                assert!(!entry.source.files.is_empty());
                for file in &entry.source.files {
                    let url = downloader.file_url(&entry, file).unwrap();
                    assert!(
                        url.starts_with("https://github.com/ggml-org/llama.cpp/releases/download/"),
                        "{url}"
                    );
                    policy
                        .check(&url)
                        .unwrap_or_else(|e| panic!("{url} refused: {e}"));
                }
            }
        }
        // The CUDA build adds the runtime DLLs only when they are missing.
        let with = runtime_entry_for(RuntimeVariant::WindowsCuda12, "b1", true);
        let without = runtime_entry_for(RuntimeVariant::WindowsCuda12, "b1", false);
        assert_eq!(with.source.files.len(), 2);
        assert_eq!(without.source.files.len(), 1);
        assert_eq!(with.license, "MIT");
        // Not pinned yet (no sha256 published): the UI says « non vérifié ».
        assert!(!with.pinned);
    }

    #[test]
    fn runtime_entry_of_this_platform_exists_on_dev_and_reference_platforms() {
        if cfg!(any(
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64"),
            target_os = "macos"
        )) {
            let entry = runtime_entry().expect("llama.cpp publishes a build here");
            assert_eq!(entry.name, RUNTIME_NAME);
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ta-desktop-llm-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn runtime_and_gguf_are_located_only_when_complete() {
        let root = tmp("locate");
        let entry = runtime_entry_for(RuntimeVariant::LinuxX64, "b1", false);
        let err = locate_runtime(&root, &entry).unwrap_err();
        assert!(err.contains("n'est pas téléchargé"), "{err}");

        let catalog = crate::models::catalog().unwrap();
        let gguf = catalog.get("qwen3.5-2b-q4_k_m").unwrap();
        let err = locate_gguf(&root, gguf).unwrap_err();
        assert!(
            err.contains("Qwen3.5 2B") && err.contains("« Modèles »"),
            "{err}"
        );
        let dir = root.join(&gguf.id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(&gguf.source.files[0].path), b"GGUF").unwrap();
        assert_eq!(
            locate_gguf(&root, gguf).unwrap(),
            dir.join("Qwen3.5-2B-Q4_K_M.gguf")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn default_cleaning_model_is_the_smallest() {
        let catalog = crate::models::catalog().unwrap();
        let m =
            default_cleaning_model(catalog, &ta_core::lang::LanguageProfile::FrEnMixed).unwrap();
        assert_eq!(m.id, "qwen3.5-2b-q4_k_m");
    }

    #[test]
    fn placement_comes_from_the_live_plan() {
        // A configuration proposed by the real calibration (6 GB GPU).
        let report: serde_json::Value =
            serde_json::from_str(include_str!("../../src/fixtures/lab-report.json")).unwrap();
        let mut balanced = report["configurations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["tier"] == "balanced")
            .unwrap()
            .clone();
        assert!(
            serde_json::from_value::<ta_models::Configuration>(balanced.clone()).is_ok(),
            "the fixture must stay a valid configuration"
        );
        let gpu = Some(LaunchPlacement {
            placement: Placement::Gpu,
            moe: MoeOffload::None,
        });
        assert_eq!(
            planned_placement(&balanced, "qwen3.5-2b-q4_k_m").unwrap(),
            gpu
        );
        // Another model than the planned one, or no plan: no placement.
        assert_eq!(planned_placement(&balanced, "other").unwrap(), None);
        assert_eq!(
            planned_placement(&serde_json::Value::Null, "x").unwrap(),
            None
        );
        // The calibration says it does not fit: refused, with the reason.
        for m in balanced["plan"]["live"]["models"].as_array_mut().unwrap() {
            if m["role"] == "cleaning" {
                m["placement"] = serde_json::json!({ "kind": "does_not_fit" });
            }
        }
        let err = planned_placement(&balanced, "qwen3.5-2b-q4_k_m").unwrap_err();
        assert!(err.contains("ne tient pas"), "{err}");
    }

    #[test]
    fn server_config_follows_the_placement() {
        let launch = CleaningLaunch {
            server: "llama-server".into(),
            model: "/m/model.gguf".into(),
            model_name: "Qwen3.5 2B".into(),
            placement: LaunchPlacement {
                placement: Placement::Hybrid { gpu_layers: 12 },
                moe: MoeOffload::None,
            },
            variant: Some(RuntimeVariant::WindowsCuda12),
        };
        let cfg = server_config(&launch);
        assert_eq!(cfg.ctx_size, CLEANING_CTX);
        let args: Vec<String> = ta_llm::build_args(&cfg, 1234, ta_llm::ServerCli::MODERN)
            .into_iter()
            .map(|a| a.into_string().unwrap())
            .collect();
        assert!(args.windows(2).any(|w| w == ["-ngl", "12"]));
        assert!(args.windows(2).any(|w| w == ["--host", "127.0.0.1"]));
        assert_eq!(
            placement_label(&launch.placement, launch.variant),
            "carte graphique (12 couches) + mémoire vive"
        );
        assert_eq!(
            placement_label(&launch.placement, Some(RuntimeVariant::LinuxX64)),
            "processeur"
        );
    }

    #[test]
    fn missing_server_fails_with_a_french_message() {
        let launch = CleaningLaunch {
            server: "/nonexistent/llama-server".into(),
            model: "/nonexistent/m.gguf".into(),
            model_name: "Qwen3.5 2B".into(),
            placement: LaunchPlacement::default(),
            variant: None,
        };
        let err = start_cleaning(&launch).unwrap_err();
        assert!(
            err.contains("Moteur d'IA locale") || err.contains("moteur d'IA locale"),
            "{err}"
        );
    }
}
