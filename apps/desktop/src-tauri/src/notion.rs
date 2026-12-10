//! « Envoyer vers Notion »: the integration token (OS keychain only), the
//! parent page chosen by the user, and the export of a project report.
//!
//! Network is only used by the commands the user triggers here (connect,
//! search pages, send). The token never goes to the interface, the logs
//! or a file: the keychain holds it and only the HTTPS transport reads it.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use ta_notion::{
    API_BASE, Client, Labels, Method, NOTION_VERSION, PageRef, ReportSource, Request, Response,
    Transport,
};
use ta_store::{SourceInput, Store};
use tauri::{AppHandle, Manager, Runtime, State};

const SETTINGS_FILE: &str = "notion.json";
const KEYRING_SERVICE: &str = "transcript-anything";
const KEYRING_USER: &str = "notion-integration-token";
const MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;

/// Where the token is kept.
pub trait SecretStore: Send + Sync {
    fn get(&self) -> Result<Option<String>, String>;
    fn set(&self, token: &str) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
}

/// The keychain of the OS (Windows Credential Manager, macOS Keychain,
/// Linux kernel keyring).
pub struct Keychain;

impl Keychain {
    fn entry() -> Result<keyring::Entry, String> {
        keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
            .map_err(|e| format!("Trousseau du système indisponible : {e}"))
    }
}

impl SecretStore for Keychain {
    fn get(&self) -> Result<Option<String>, String> {
        match Self::entry()?.get_password() {
            Ok(token) => Ok(Some(token)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("Trousseau du système illisible : {e}")),
        }
    }

    fn set(&self, token: &str) -> Result<(), String> {
        Self::entry()?
            .set_password(token)
            .map_err(|e| format!("La clé n'a pas pu être rangée dans le trousseau : {e}"))
    }

    fn delete(&self) -> Result<(), String> {
        match Self::entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("La clé n'a pas pu être retirée du trousseau : {e}")),
        }
    }
}

/// Non-secret settings (`notion.json`): who we are connected as, the
/// parent page and the page of each exported project.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotionSettings {
    pub bot: Option<String>,
    pub workspace: Option<String>,
    pub parent: Option<PageRef>,
    /// Project id → Notion page id.
    pub exports: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NotionStatus {
    pub connected: bool,
    pub bot: Option<String>,
    pub workspace: Option<String>,
    pub parent: Option<PageRef>,
}

#[derive(Clone)]
pub struct Notion {
    secrets: Arc<dyn SecretStore>,
    config_dir: Option<PathBuf>,
    settings: Arc<Mutex<NotionSettings>>,
}

impl Notion {
    pub fn new(secrets: Arc<dyn SecretStore>, config_dir: Option<PathBuf>) -> Self {
        let settings = config_dir
            .as_deref()
            .and_then(|d| std::fs::read(d.join(SETTINGS_FILE)).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            secrets,
            config_dir,
            settings: Arc::new(Mutex::new(settings)),
        }
    }

    pub fn settings(&self) -> NotionSettings {
        self.settings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn update(&self, change: impl FnOnce(&mut NotionSettings)) -> Result<(), String> {
        let snapshot = {
            let mut s = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            change(&mut s);
            s.clone()
        };
        let Some(dir) = &self.config_dir else {
            return Ok(());
        };
        write_settings(dir, &snapshot)
    }

    pub fn status(&self) -> NotionStatus {
        let s = self.settings();
        NotionStatus {
            connected: matches!(self.secrets.get(), Ok(Some(_))),
            bot: s.bot,
            workspace: s.workspace,
            parent: s.parent,
        }
    }

    fn token(&self) -> Result<String, String> {
        self.secrets.get()?.ok_or_else(|| {
            "Notion n'est pas connecté : ajoutez la clé de l'intégration dans Réglages → Intégrations."
                .to_owned()
        })
    }

    /// Checks the token with Notion, then keeps it in the keychain.
    pub fn connect<T: Transport>(
        &self,
        token: &str,
        client: &Client<T>,
    ) -> Result<NotionStatus, String> {
        let token = token.trim();
        validate_token(token)?;
        let bot = client.me().map_err(|e| e.to_string())?;
        self.secrets.set(token)?;
        self.update(|s| {
            s.bot = Some(bot.name);
            s.workspace = bot.workspace;
        })?;
        Ok(self.status())
    }

    pub fn disconnect(&self) -> Result<NotionStatus, String> {
        self.secrets.delete()?;
        self.update(|s| *s = NotionSettings::default())?;
        Ok(self.status())
    }

    pub fn set_parent(&self, page: PageRef) -> Result<NotionStatus, String> {
        self.update(|s| s.parent = Some(page))?;
        Ok(self.status())
    }

    /// Sends the report of a project under the chosen parent page, or
    /// updates the page of its previous export.
    pub fn export<T: Transport>(
        &self,
        store: &Store,
        project_id: &str,
        language: &str,
        frames_dir: Option<PathBuf>,
        client: &Client<T>,
    ) -> Result<ta_notion::Exported, String> {
        let parent = self.settings().parent.ok_or_else(|| {
            "Choisissez d'abord la page Notion qui accueillera les comptes rendus.".to_owned()
        })?;
        let detail = store
            .project(project_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Ce projet n'existe plus.".to_owned())?;
        let synthesis = detail
            .synthesis
            .as_ref()
            .ok_or_else(|| "Ce projet n'a pas encore de synthèse.".to_owned())?;
        let sources = report_sources(store, &detail.sources);
        let date = format_date(&synthesis.generated_at, language);
        let document = match &synthesis.course {
            // The course sheet; its images are uploaded with the page.
            Some(course) => ta_notion::course_report(
                &detail.project.title,
                course,
                &detail.prefs,
                &sources,
                frames_dir.as_deref(),
                &date,
                &ta_notion::CourseLabels::for_language(language),
            ),
            None => ta_notion::project_report(
                &detail.project.title,
                synthesis,
                &sources,
                &date,
                &Labels::for_language(language),
            ),
        };
        let existing = self.settings().exports.get(project_id).cloned();
        let exported = client
            .export(&document, &parent.id, existing.as_deref())
            .map_err(|e| e.to_string())?;
        let page_id = exported.page_id.clone();
        self.update(|s| {
            s.exports.insert(project_id.to_owned(), page_id);
        })?;
        Ok(exported)
    }
}

fn write_settings(dir: &Path, settings: &NotionSettings) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .and_then(|()| {
            std::fs::write(
                dir.join(SETTINGS_FILE),
                serde_json::to_vec_pretty(settings).unwrap_or_default(),
            )
        })
        .map_err(|e| format!("Réglage Notion non enregistré : {e}"))
}

/// Internal integration tokens start with `ntn_` (or `secret_` for older
/// ones). Checked before any network call.
pub fn validate_token(token: &str) -> Result<(), String> {
    let known = token.starts_with("ntn_") || token.starts_with("secret_");
    if !known || token.len() < 20 || token.chars().any(|c| !c.is_ascii_graphic()) {
        return Err(
            "Cette clé ne ressemble pas à une clé d'intégration Notion (elle commence par « ntn_ »)."
                .into(),
        );
    }
    Ok(())
}

/// Title and web link of each source (YouTube video, web page, library
/// transcript imported from a link).
pub fn report_sources(store: &Store, sources: &[ta_store::ProjectSource]) -> Vec<ReportSource> {
    sources
        .iter()
        .map(|s| {
            let url = match &s.input {
                SourceInput::Youtube { url } | SourceInput::Web { url } => Some(url.clone()),
                _ => s
                    .transcript_id
                    .as_deref()
                    .and_then(|id| store.get(id).ok().flatten())
                    .and_then(|t| match t.transcript.source {
                        ta_core::transcript::SourceKind::Url { url } => Some(url),
                        _ => None,
                    }),
            };
            ReportSource {
                id: s.id.clone(),
                title: s.title.clone(),
                url,
            }
        })
        .collect()
}

/// `2026-12-10T…` → `10/12/2026` (French) or `2026-12-10`.
pub fn format_date(rfc3339: &str, language: &str) -> String {
    let day = rfc3339.get(..10).unwrap_or(rfc3339);
    let parts: Vec<&str> = day.split('-').collect();
    match parts.as_slice() {
        [y, m, d] if !language.starts_with("en") => format!("{d}/{m}/{y}"),
        _ => day.to_owned(),
    }
}

/// HTTPS to api.notion.com with the token of the keychain.
pub struct HttpsTransport {
    agent: ureq::Agent,
    token: String,
}

impl std::fmt::Debug for HttpsTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HttpsTransport { token: <hidden> }")
    }
}

impl HttpsTransport {
    pub fn new(token: String) -> Self {
        let config = ureq::Agent::config_builder()
            .tls_config(ta_models::download::https_tls_config())
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(90)))
            .user_agent("TranscriptAnything")
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
            token,
        }
    }
}

impl Transport for HttpsTransport {
    fn send(&self, request: &Request) -> Result<Response, String> {
        let url = format!("{API_BASE}{}", request.path);
        let auth = format!("Bearer {}", self.token);
        let body = request
            .body
            .as_ref()
            .map(|b| serde_json::to_vec(b).unwrap_or_default());
        macro_rules! with_headers {
            ($builder:expr) => {
                $builder
                    .header("Authorization", &auth)
                    .header("Notion-Version", NOTION_VERSION)
                    .header("Accept", "application/json")
            };
        }
        let result = match request.method {
            Method::Get => with_headers!(self.agent.get(&url)).call(),
            Method::Delete => with_headers!(self.agent.delete(&url)).call(),
            Method::Post if request.upload.is_some() => {
                let upload = request.upload.as_ref().expect("checked");
                let (content_type, body) = multipart(upload, &boundary());
                with_headers!(self.agent.post(&url))
                    .header("Content-Type", &content_type)
                    .send(body)
            }
            Method::Post => with_headers!(self.agent.post(&url))
                .header("Content-Type", "application/json")
                .send(body.unwrap_or_default()),
            Method::Patch => with_headers!(self.agent.patch(&url))
                .header("Content-Type", "application/json")
                .send(body.unwrap_or_default()),
        };
        // Errors never include the token (it is only in a header).
        let response = result.map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok());
        let mut bytes = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_RESPONSE_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let body = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        Ok(Response {
            status,
            body,
            retry_after,
        })
    }
}

/// A `multipart/form-data` boundary unlikely to appear in a JPEG.
fn boundary() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("----TranscriptAnything{nanos:x}")
}

/// The `file` field of a File Upload « send » call: content type and body.
pub fn multipart(upload: &ta_notion::Upload, boundary: &str) -> (String, Vec<u8>) {
    let name: String = upload
        .file_name
        .chars()
        .map(|c| if c == '"' || c.is_control() { '_' } else { c })
        .collect();
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: {}\r\n\r\n",
        upload.content_type
    )
    .into_bytes();
    body.extend_from_slice(&upload.bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

fn library_store<R: Runtime>(app: &AppHandle<R>) -> Result<Arc<Store>, String> {
    app.try_state::<crate::library::Library>()
        .ok_or_else(|| "Bibliothèque indisponible.".to_owned())?
        .store()
}

async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|e| format!("Tâche Notion interrompue : {e}"))?
}

#[tauri::command]
pub fn notion_status(state: State<'_, Notion>) -> NotionStatus {
    state.status()
}

#[tauri::command]
pub async fn notion_connect(
    state: State<'_, Notion>,
    token: String,
) -> Result<NotionStatus, String> {
    let notion = state.inner().clone();
    blocking(move || {
        validate_token(token.trim())?;
        let client = Client::new(HttpsTransport::new(token.trim().to_owned()));
        notion.connect(&token, &client)
    })
    .await
}

#[tauri::command]
pub fn notion_disconnect(state: State<'_, Notion>) -> Result<NotionStatus, String> {
    state.disconnect()
}

#[tauri::command]
pub async fn notion_search(
    state: State<'_, Notion>,
    query: String,
) -> Result<Vec<PageRef>, String> {
    let notion = state.inner().clone();
    blocking(move || {
        let client = Client::new(HttpsTransport::new(notion.token()?));
        client.search_pages(&query).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub fn notion_set_parent(state: State<'_, Notion>, page: PageRef) -> Result<NotionStatus, String> {
    state.set_parent(page)
}

#[tauri::command]
pub async fn notion_export_project<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Notion>,
    project_id: String,
    language: String,
) -> Result<ta_notion::Exported, String> {
    let notion = state.inner().clone();
    let store = library_store(&app)?;
    let frames = app
        .try_state::<crate::project::ProjectManager>()
        .and_then(|m| m.frames_dir(&project_id));
    blocking(move || {
        let client = Client::new(HttpsTransport::new(notion.token()?));
        notion.export(&store, &project_id, &language, frames, &client)
    })
    .await
}

pub fn setup<R: Runtime>(app: &AppHandle<R>) {
    app.manage(Notion::new(
        Arc::new(Keychain),
        app.path().app_config_dir().ok(),
    ));
}

#[cfg(test)]
mod tests;
