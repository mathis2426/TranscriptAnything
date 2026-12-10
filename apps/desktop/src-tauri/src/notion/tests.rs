use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use ta_core::transcript::{ActionItem, Summary, Transcript};
use ta_notion::{Client, Method, PageRef, Request, Response, Transport};
use ta_store::{Origin, Store};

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

fn meeting_with_summary(store: &Store, with_summary: bool) -> String {
    let transcript: Transcript = serde_json::from_value(json!({
        "id": "m1", "title": "Point budget", "source": { "kind": "meeting" },
        "created_at": "2026-12-10T09:00:00Z", "duration": 60.0,
        "profile": { "kind": "french" },
        "speakers": [{ "id": 0, "label": "Locuteur 1", "name": "Alice", "track": null }],
        "segments": [{ "id": 1, "rev": 1, "state": "sealed", "track": "mic", "speaker": 0,
            "words": [{ "text": "Bonjour", "t0": 2.0, "t1": 2.5, "confidence": null, "lang": null }],
            "stable_len": 1, "edits": [] }],
        "chapters": [], "summary": null
    }))
    .unwrap();
    store.save(&transcript, Origin::Meeting).unwrap();
    if with_summary {
        let summary = Summary {
            overview: "Budget 2027.".into(),
            key_points: vec!["Hausse de 5 %".into()],
            actions: vec![ActionItem {
                what: "Envoyer le fichier".into(),
                owner: Some("Alice".into()),
                due: Some("vendredi".into()),
                t: None,
            }],
            ..Summary::default()
        };
        store.set_summary("m1", Some(&summary)).unwrap();
    }
    "m1".into()
}

fn sent_text(requests: &[Request]) -> String {
    requests
        .iter()
        .filter_map(|r| r.body.as_ref())
        .map(Value::to_string)
        .collect()
}

#[test]
fn a_summary_is_sent_then_updated_in_place() {
    let dir = scratch("export");
    let store = Store::open_in_memory().unwrap();
    let id = meeting_with_summary(&store, true);
    let notion = Notion::new(Arc::new(MemorySecrets::default()), Some(dir.clone()));

    let client = quick(FakeNotion::default());
    let no_parent = notion.export(&store, &id, "fr", true, &client).unwrap_err();
    assert!(no_parent.contains("page Notion"));
    assert!(
        client.transport().requests.lock().unwrap().is_empty(),
        "nothing is sent before a parent page is chosen"
    );

    let parent = PageRef {
        id: "parent".into(),
        title: "Comptes rendus".into(),
        url: "u".into(),
    };
    notion.set_parent(parent).unwrap();
    let first = notion.export(&store, &id, "fr", true, &client).unwrap();
    assert!(!first.updated);
    let text = sent_text(&client.transport().requests.lock().unwrap());
    assert!(text.contains("Point budget"));
    assert!(text.contains("Envoyer le fichier (responsable : Alice, échéance : vendredi)"));
    assert!(text.contains("00:02 · Alice"), "{text}");
    assert!(text.contains("10/12/2026"));

    // Without the transcript toggle, only the summary is sent.
    let client = quick(FakeNotion::default());
    notion.export(&store, &id, "fr", false, &client).unwrap();
    let text = sent_text(&client.transport().requests.lock().unwrap());
    assert!(!text.contains("Bonjour"));

    // The page is remembered (survives a restart) and updated next time.
    let again = Notion::new(Arc::new(MemorySecrets::default()), Some(dir.clone()));
    let client = quick(FakeNotion::default());
    let second = again.export(&store, &id, "fr", true, &client).unwrap();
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
fn an_item_without_summary_needs_the_transcript() {
    let dir = scratch("nosummary");
    let store = Store::open_in_memory().unwrap();
    let id = meeting_with_summary(&store, false);
    let notion = Notion::new(Arc::new(MemorySecrets::default()), Some(dir.clone()));
    notion
        .set_parent(PageRef {
            id: "parent".into(),
            title: "x".into(),
            url: "u".into(),
        })
        .unwrap();
    let client = quick(FakeNotion::default());
    let err = notion
        .export(&store, &id, "fr", false, &client)
        .unwrap_err();
    assert!(err.contains("compte rendu"));
    assert!(notion.export(&store, &id, "fr", true, &client).is_ok());
    assert!(
        notion
            .export(&store, "absent", "fr", true, &client)
            .is_err()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dates_follow_the_language() {
    assert_eq!(format_date("2026-12-10T09:00:00Z", "fr"), "10/12/2026");
    assert_eq!(format_date("2026-12-10T09:00:00Z", "en"), "2026-12-10");
}
