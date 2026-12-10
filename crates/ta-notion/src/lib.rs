//! Notion export through the official REST API.
//!
//! Network is only used when the user asks for it (connect, search a
//! parent page, « Envoyer vers Notion »). The HTTP layer is a
//! [`Transport`] given by the application (so this crate has no TLS or
//! HTTP dependency and tests run without network). The client respects
//! the API limits: about three requests per second, `Retry-After` on 429 /
//! 529, at most 100 blocks per request and 2000 characters per rich text.
//!
//! The integration token is never stored or logged here: the transport
//! holds it (the application keeps it in the OS keychain).

pub mod blocks;
pub mod course;
pub mod report;

#[cfg(test)]
mod tests;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use blocks::{Block, Document, ImageSource, Span};
pub use course::{CourseLabels, course_report};
pub use report::{Labels, ReportSource, project_report, youtube_at};

/// Base URL of the API.
pub const API_BASE: &str = "https://api.notion.com/v1";
/// Value of the `Notion-Version` header.
pub const NOTION_VERSION: &str = "2026-03-11";
/// Pause between two requests (the API allows about three per second).
pub const MIN_INTERVAL: Duration = Duration::from_millis(350);
/// Retries of a rate-limited (or, for GET / DELETE, failed) request.
pub const MAX_RETRIES: u32 = 5;
/// Longest wait accepted from `Retry-After`.
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }

    fn idempotent(self) -> bool {
        matches!(self, Method::Get | Method::Delete)
    }
}

/// One request: the path is relative to [`API_BASE`] (`/pages`).
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub method: Method,
    pub path: String,
    pub body: Option<Value>,
    /// A file sent as `multipart/form-data` (field `file`) instead of
    /// the JSON body: the « send » step of the File Upload API.
    pub upload: Option<Upload>,
}

/// The bytes of a file to upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload {
    pub file_name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// Largest file sent in one part (the API's single-part limit is 20 MB).
pub const MAX_UPLOAD_BYTES: usize = 20 * 1024 * 1024;

/// The answer of the API (any status).
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: Value,
    /// `Retry-After` header, in seconds.
    pub retry_after: Option<u64>,
}

/// HTTP layer: adds the token, `Notion-Version` and JSON headers. An
/// error is a network failure (no answer), in plain words.
pub trait Transport: Send + Sync {
    fn send(&self, request: &Request) -> Result<Response, String>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NotionError {
    #[error("Notion est injoignable : {0}")]
    Network(String),
    #[error("Notion refuse la clé de l'intégration : vérifiez-la dans Réglages → Intégrations.")]
    Unauthorized,
    #[error(
        "Notion ne trouve pas cette page : partagez-la avec l'intégration (menu ••• → Connexions) ou choisissez-en une autre."
    )]
    NotFound,
    #[error("Notion est très sollicité : réessayez dans quelques minutes.")]
    RateLimited,
    #[error("Notion a refusé la demande ({status}) : {message}")]
    Api { status: u16, message: String },
}

/// A page the integration can see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageRef {
    pub id: String,
    pub title: String,
    pub url: String,
}

/// The bot of the integration (`GET /users/me`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotInfo {
    pub name: String,
    pub workspace: Option<String>,
}

/// Result of an export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exported {
    pub page_id: String,
    pub url: String,
    /// The page of an earlier export was updated in place.
    pub updated: bool,
}

type Sleep = Box<dyn Fn(Duration) + Send + Sync>;

pub struct Client<T: Transport> {
    transport: T,
    sleep: Sleep,
    min_interval: Duration,
    last: Mutex<Option<Instant>>,
}

impl<T: Transport> Client<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            sleep: Box::new(std::thread::sleep),
            min_interval: MIN_INTERVAL,
            last: Mutex::new(None),
        }
    }

    /// Replaces the pauses (tests).
    pub fn with_sleep(mut self, sleep: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        self.sleep = Box::new(sleep);
        self
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    fn throttle(&self) {
        let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(at) = *last {
            let since = at.elapsed();
            if since < self.min_interval {
                (self.sleep)(self.min_interval - since);
            }
        }
        *last = Some(Instant::now());
    }

    /// Sends a request, waiting and retrying as the API asks.
    pub fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, NotionError> {
        self.send(Request {
            method,
            path: path.to_owned(),
            body,
            upload: None,
        })
    }

    fn send(&self, request: Request) -> Result<Value, NotionError> {
        let method = request.method;
        let mut attempt = 0;
        loop {
            self.throttle();
            let response = self
                .transport
                .send(&request)
                .map_err(NotionError::Network)?;
            let status = response.status;
            if (200..300).contains(&status) {
                return Ok(response.body);
            }
            let retryable = status == 429
                || status == 529
                || (method.idempotent() && matches!(status, 500 | 502 | 503 | 504));
            if retryable && attempt < MAX_RETRIES {
                let wait = response
                    .retry_after
                    .or_else(|| {
                        response.body["additional_data"]["retry_after"]
                            .as_str()
                            .and_then(|s| s.parse().ok())
                    })
                    .map(Duration::from_secs)
                    .unwrap_or_else(|| Duration::from_secs(1 << attempt.min(5)))
                    .min(MAX_RETRY_AFTER);
                (self.sleep)(wait);
                attempt += 1;
                continue;
            }
            return Err(match status {
                401 => NotionError::Unauthorized,
                404 => NotionError::NotFound,
                429 | 529 => NotionError::RateLimited,
                _ => NotionError::Api {
                    status,
                    message: response.body["message"]
                        .as_str()
                        .unwrap_or("réponse inattendue")
                        .to_owned(),
                },
            });
        }
    }

    /// Checks the token: the bot of the integration and its workspace.
    pub fn me(&self) -> Result<BotInfo, NotionError> {
        let body = self.call(Method::Get, "/users/me", None)?;
        Ok(BotInfo {
            name: body["name"].as_str().unwrap_or("Notion").to_owned(),
            workspace: body["bot"]["workspace_name"].as_str().map(str::to_owned),
        })
    }

    /// Pages shared with the integration whose title matches `query`
    /// (all of them, most recently edited first, when it is empty).
    pub fn search_pages(&self, query: &str) -> Result<Vec<PageRef>, NotionError> {
        let mut body = json!({
            "filter": { "property": "object", "value": "page" },
            "page_size": 50,
        });
        if query.trim().is_empty() {
            body["sort"] = json!({ "timestamp": "last_edited_time", "direction": "descending" });
        } else {
            body["query"] = json!(query.trim());
        }
        let result = self.call(Method::Post, "/search", Some(body))?;
        Ok(result["results"]
            .as_array()
            .map(|pages| {
                pages
                    .iter()
                    .filter(|p| !trashed(p))
                    .filter_map(page_ref)
                    .collect()
            })
            .unwrap_or_default())
    }

    /// The page, or `None` when it no longer exists, is in the trash or
    /// is not shared with the integration anymore.
    pub fn page(&self, id: &str) -> Result<Option<PageRef>, NotionError> {
        match self.call(Method::Get, &format!("/pages/{id}"), None) {
            Ok(page) if trashed(&page) => Ok(None),
            Ok(page) => Ok(page_ref(&page)),
            Err(NotionError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Uploads a small file (File Upload API: create, then send its bytes);
    /// returns the id to put in an image block.
    pub fn upload_file(&self, upload: Upload) -> Result<String, NotionError> {
        if upload.bytes.is_empty() || upload.bytes.len() > MAX_UPLOAD_BYTES {
            return Err(NotionError::Api {
                status: 400,
                message: "fichier vide ou trop gros".into(),
            });
        }
        let created = self.call(
            Method::Post,
            "/file_uploads",
            Some(json!({ "filename": upload.file_name, "content_type": upload.content_type })),
        )?;
        let id = created["id"]
            .as_str()
            .filter(|id| {
                !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            })
            .ok_or_else(|| NotionError::Api {
                status: 200,
                message: "envoi de fichier sans identifiant".into(),
            })?
            .to_owned();
        self.send(Request {
            method: Method::Post,
            path: format!("/file_uploads/{id}/send"),
            body: None,
            upload: Some(upload),
        })?;
        Ok(id)
    }

    /// Uploads the local images of the document; an image that cannot be
    /// read or sent keeps its caption only.
    fn upload_images(&self, blocks: &[Block]) -> Vec<Block> {
        blocks
            .iter()
            .map(|b| match b {
                Block::Image {
                    source: ImageSource::File(path),
                    caption,
                } => {
                    let uploaded = std::fs::read(path).ok().and_then(|bytes| {
                        let file_name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "image".into());
                        self.upload_file(Upload {
                            content_type: content_type_of(&file_name).into(),
                            file_name,
                            bytes,
                        })
                        .ok()
                    });
                    Block::Image {
                        source: match uploaded {
                            Some(id) => ImageSource::Uploaded(id),
                            None => ImageSource::File(path.clone()),
                        },
                        caption: caption.clone(),
                    }
                }
                other => other.clone(),
            })
            .collect()
    }

    /// Sends the document under `parent_id`. With `existing` (the page of
    /// an earlier export, still there), that page is updated in place:
    /// new title, content replaced. Otherwise a new page is created.
    pub fn export(
        &self,
        document: &Document,
        parent_id: &str,
        existing: Option<&str>,
    ) -> Result<Exported, NotionError> {
        let blocks: Vec<Value> = self
            .upload_images(&document.blocks)
            .iter()
            .map(Block::to_json)
            .collect();
        let title = title_property(&document.title);
        if let Some(id) = existing
            && let Some(page) = self.page(id)?
        {
            self.erase(&page.id, &title)?;
            self.append(&page.id, &blocks)?;
            return Ok(Exported {
                page_id: page.id,
                url: page.url,
                updated: true,
            });
        }
        let first = blocks.len().min(blocks::MAX_ARRAY);
        let created = self.call(
            Method::Post,
            "/pages",
            Some(json!({
                "parent": { "type": "page_id", "page_id": parent_id },
                "properties": title,
                "children": &blocks[..first],
            })),
        )?;
        let page = page_ref(&created).ok_or_else(|| NotionError::Api {
            status: 200,
            message: "page créée sans identifiant".into(),
        })?;
        self.append(&page.id, &blocks[first..])?;
        Ok(Exported {
            page_id: page.id,
            url: page.url,
            updated: false,
        })
    }

    /// New title and empty content. `erase_content` clears the page in one
    /// request; if the API refuses it, the blocks are deleted one by one.
    fn erase(&self, page_id: &str, title: &Value) -> Result<(), NotionError> {
        let path = format!("/pages/{page_id}");
        match self.call(
            Method::Patch,
            &path,
            Some(json!({ "properties": title, "erase_content": true })),
        ) {
            Ok(_) => return Ok(()),
            Err(NotionError::Api { status: 400, .. }) => {}
            Err(e) => return Err(e),
        }
        self.call(Method::Patch, &path, Some(json!({ "properties": title })))?;
        loop {
            let children = self.call(
                Method::Get,
                &format!("/blocks/{page_id}/children?page_size=100"),
                None,
            )?;
            let ids: Vec<String> = children["results"]
                .as_array()
                .map(|r| {
                    r.iter()
                        .filter_map(|b| b["id"].as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                return Ok(());
            }
            for id in ids {
                match self.call(Method::Delete, &format!("/blocks/{id}"), None) {
                    Ok(_) | Err(NotionError::NotFound) => {}
                    Err(e) => return Err(e),
                }
            }
            if !children["has_more"].as_bool().unwrap_or(false) {
                return Ok(());
            }
        }
    }

    fn append(&self, page_id: &str, blocks: &[Value]) -> Result<(), NotionError> {
        for batch in blocks.chunks(blocks::MAX_ARRAY) {
            self.call(
                Method::Patch,
                &format!("/blocks/{page_id}/children"),
                Some(json!({ "children": batch })),
            )?;
        }
        Ok(())
    }
}

fn content_type_of(file_name: &str) -> &'static str {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else {
        "image/jpeg"
    }
}

fn title_property(title: &str) -> Value {
    let title = if title.trim().is_empty() {
        "Transcript Anything"
    } else {
        title
    };
    json!({ "title": { "title": blocks::rich_text(&[Span::plain(title)]) } })
}

fn trashed(page: &Value) -> bool {
    page["in_trash"].as_bool().unwrap_or(false) || page["archived"].as_bool().unwrap_or(false)
}

/// Id, title and URL of a page object.
fn page_ref(page: &Value) -> Option<PageRef> {
    let id = page["id"].as_str()?.to_owned();
    let title = page["properties"]
        .as_object()
        .and_then(|props| props.values().find(|p| p["type"] == "title"))
        .and_then(|p| p["title"].as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i["plain_text"].as_str().or(i["text"]["content"].as_str()))
                .collect::<String>()
        })
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "Sans titre".to_owned());
    let url = page["url"].as_str().unwrap_or_default().to_owned();
    Some(PageRef { id, title, url })
}
