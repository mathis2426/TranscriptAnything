use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use ta_core::project::{Anchor, KeyPoint, ProjectSynthesis, SourceRef, Theme};
use ta_notion::{Client, Method, PageRef, Request, Response, Transport};
use ta_store::{SourceInput, Store};

use super::*;

#[derive(Default)]
struct MemorySecrets(Mutex<Option<String>>);

impl SecretStore for MemorySecrets {
    fn get(&self) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set(&self, token: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(token.to_owned());
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

/// Answers like Notion and records the requests.
#[derive(Default)]
struct FakeNotion {
    requests: Mutex<Vec<Request>>,
    refuse: bool,
}

impl Transport for FakeNotion {
    fn send(&self, request: &Request) -> Result<Response, String> {
        self.requests.lock().unwrap().push(request.clone());
        let page = |id: &str| json!({ "id": id, "url": format!("https://www.notion.so/{id}"), "properties": {} });
        let (status, body) = match (request.method, request.path.as_str()) {
            _ if self.refuse => (401, json!({ "message": "API token is invalid." })),
            (Method::Get, "/users/me") => (
                200,
                json!({ "name": "TA", "bot": { "workspace_name": "Maison" } }),
            ),
            (Method::Post, "/pages") => (200, page("report")),
            (Method::Get, p) if p.starts_with("/pages/") => (200, page(&p["/pages/".len()..])),
            _ => (200, json!({})),
        };
        Ok(Response {
            status,
            body,
            retry_after: None,
        })
    }
}

const TOKEN: &str = "ntn_0123456789abcdefghijklmnop";

fn quick<T: Transport>(t: T) -> Client<T> {
    Client::new(t).with_sleep(|_| {})
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ta-notion-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn tokens_are_checked_then_kept_in_the_keychain_only() {
    let dir = scratch("token");
    let secrets = Arc::new(MemorySecrets::default());
    let notion = Notion::new(secrets.clone(), Some(dir.clone()));
    assert!(validate_token("pas une clé").is_err());
    assert!(
        notion
            .connect("ntn_short", &quick(FakeNotion::default()))
            .is_err()
    );

    let refused = notion.connect(
        TOKEN,
        &quick(FakeNotion {
            refuse: true,
            ..Default::default()
        }),
    );
    assert!(refused.unwrap_err().contains("Réglages"));
    assert!(!notion.status().connected);

    let status = notion
        .connect(&format!("  {TOKEN}\n"), &quick(FakeNotion::default()))
        .unwrap();
    assert!(status.connected);
    assert_eq!(status.workspace.as_deref(), Some("Maison"));
    assert_eq!(secrets.get().unwrap().as_deref(), Some(TOKEN));
    let file = std::fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
    assert!(
        !file.contains(TOKEN),
        "the token is never written to a file"
    );
    assert!(!format!("{:?}", HttpsTransport::new(TOKEN.into())).contains(TOKEN));

    let status = notion.disconnect().unwrap();
    assert!(!status.connected);
    assert!(secrets.get().unwrap().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

fn project_with_synthesis(store: &Store) -> String {
    let project = store.create_project("UI design").unwrap();
    let video = store
        .add_project_source(
            &project.id,
            &SourceInput::Youtube {
                url: "https://youtu.be/abc".into(),
            },
            "Grilles",
        )
        .unwrap();
    let synthesis = ProjectSynthesis {
        overview: "Vue".into(),
        themes: vec![Theme {
            title: "Grilles".into(),
            summary: String::new(),
            points: vec![KeyPoint {
                text: "Grille de 8 px".into(),
                refs: vec![SourceRef {
                    source_id: video.id.clone(),
                    anchor: Some(Anchor::Time { t: 61.0 }),
                }],
            }],
        }],
        outline: Vec::new(),
        generated_at: "2026-12-10T09:00:00Z".into(),
        source_ids: vec![video.id],
        fallback: false,
        course: None,
    };
    store
        .set_project_synthesis(&project.id, Some(&synthesis))
        .unwrap();
    project.id
}

fn sent_text(requests: &[Request]) -> String {
    requests
        .iter()
        .filter_map(|r| r.body.as_ref())
        .map(Value::to_string)
        .collect()
}

#[test]
fn a_project_is_sent_then_updated_in_place() {
    let dir = scratch("export");
    let store = Store::open_in_memory().unwrap();
    let id = project_with_synthesis(&store);
    let notion = Notion::new(Arc::new(MemorySecrets::default()), Some(dir.clone()));

    let client = quick(FakeNotion::default());
    let no_parent = notion.export(&store, &id, "fr", None, &client).unwrap_err();
    assert!(no_parent.contains("page Notion"));
    assert!(
        client.transport().requests.lock().unwrap().is_empty(),
        "nothing is sent before a parent page is chosen"
    );

    let parent = PageRef {
        id: "parent".into(),
        title: "Cours".into(),
        url: "u".into(),
    };
    notion.set_parent(parent).unwrap();
    let first = notion.export(&store, &id, "fr", None, &client).unwrap();
    assert!(!first.updated);
    let text = sent_text(&client.transport().requests.lock().unwrap());
    assert!(text.contains("https://youtu.be/abc?t=61s"));
    assert!(text.contains("10/12/2026"));

    // The page is remembered (survives a restart) and updated next time.
    let again = Notion::new(Arc::new(MemorySecrets::default()), Some(dir.clone()));
    let client = quick(FakeNotion::default());
    let second = again.export(&store, &id, "fr", None, &client).unwrap();
    assert!(second.updated);
    assert_eq!(second.page_id, "report");
    let requests = client.transport().requests.lock().unwrap();
    assert!(
        !requests
            .iter()
            .any(|r| r.method == Method::Post && r.path == "/pages")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dates_follow_the_language() {
    assert_eq!(format_date("2026-12-10T09:00:00Z", "fr"), "10/12/2026");
    assert_eq!(format_date("2026-12-10T09:00:00Z", "en"), "2026-12-10");
}

#[test]
fn images_are_sent_as_one_multipart_file_field() {
    let upload = ta_notion::Upload {
        file_name: "ps-a\"b-42.jpg".into(),
        content_type: "image/jpeg".into(),
        bytes: vec![0xFF, 0xD8, 0xFF],
    };
    let (content_type, body) = multipart(&upload, "XYZ");
    assert_eq!(content_type, "multipart/form-data; boundary=XYZ");
    let head = b"--XYZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"ps-a_b-42.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n";
    assert!(body.starts_with(head));
    assert_eq!(&body[head.len()..head.len() + 3], &[0xFF, 0xD8, 0xFF]);
    assert!(body.ends_with(b"\r\n--XYZ--\r\n"));
}
