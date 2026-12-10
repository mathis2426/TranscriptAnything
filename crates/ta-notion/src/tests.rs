use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use ta_core::transcript::Transcript;

use crate::blocks::{MAX_TEXT_CHARS, rich_text};
use crate::*;

type Handler = Box<dyn Fn(&Request, usize) -> Response + Send + Sync>;

/// Records the requests and answers with `handler(request, n)` where `n`
/// counts the requests with the same method and path.
struct FakeTransport {
    requests: Mutex<Vec<Request>>,
    handler: Handler,
}

impl FakeTransport {
    fn new(handler: impl Fn(&Request, usize) -> Response + Send + Sync + 'static) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            handler: Box::new(handler),
        }
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

impl Transport for FakeTransport {
    fn send(&self, request: &Request) -> Result<Response, String> {
        let mut all = self.requests.lock().unwrap();
        let n = all
            .iter()
            .filter(|r| r.method == request.method && r.path == request.path)
            .count();
        all.push(request.clone());
        drop(all);
        Ok((self.handler)(request, n))
    }
}

fn ok(body: Value) -> Response {
    Response {
        status: 200,
        body,
        retry_after: None,
    }
}

fn page(id: &str, title: &str) -> Value {
    json!({
        "object": "page",
        "id": id,
        "url": format!("https://www.notion.so/{id}"),
        "in_trash": false,
        "properties": { "title": { "type": "title", "title": [{ "plain_text": title }] } },
    })
}

fn client(transport: FakeTransport) -> (Client<FakeTransport>, Arc<Mutex<Vec<Duration>>>) {
    let waits = Arc::new(Mutex::new(Vec::new()));
    let w = waits.clone();
    let c = Client::new(transport).with_sleep(move |d| w.lock().unwrap().push(d));
    (c, waits)
}

fn document(blocks: usize) -> Document {
    Document {
        title: "UI design".into(),
        blocks: (0..blocks)
            .map(|i| Block::bullet(vec![Span::plain(format!("point {i}"))]))
            .collect(),
    }
}

fn children_of(request: &Request) -> usize {
    request.body.as_ref().unwrap()["children"]
        .as_array()
        .unwrap()
        .len()
}

#[test]
fn a_new_page_is_created_with_at_most_100_blocks_per_request() {
    let transport = FakeTransport::new(|r, _| match (r.method, r.path.as_str()) {
        (Method::Post, "/pages") => ok(page("new-page", "UI design")),
        _ => ok(json!({ "results": [] })),
    });
    let (client, _) = client(transport);
    let exported = client.export(&document(230), "parent-1", None).unwrap();
    assert_eq!(exported.page_id, "new-page");
    assert!(!exported.updated);
    let requests = client.transport().requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        requests[0].body.as_ref().unwrap()["parent"]["page_id"],
        "parent-1"
    );
    assert_eq!(
        requests[0].body.as_ref().unwrap()["properties"]["title"]["title"][0]["text"]["content"],
        "UI design"
    );
    assert_eq!(children_of(&requests[0]), 100);
    assert_eq!(requests[1].path, "/blocks/new-page/children");
    assert_eq!(children_of(&requests[1]), 100);
    assert_eq!(children_of(&requests[2]), 30);
}

#[test]
fn a_second_export_replaces_the_content_of_the_same_page() {
    let transport = FakeTransport::new(|r, _| match (r.method, r.path.as_str()) {
        (Method::Get, "/pages/old") => ok(page("old", "Ancien titre")),
        _ => ok(json!({})),
    });
    let (client, _) = client(transport);
    let exported = client
        .export(&document(3), "parent-1", Some("old"))
        .unwrap();
    assert!(exported.updated);
    assert_eq!(exported.url, "https://www.notion.so/old");
    let requests = client.transport().requests();
    let methods: Vec<_> = requests
        .iter()
        .map(|r| (r.method, r.path.as_str()))
        .collect();
    assert_eq!(
        methods,
        [
            (Method::Get, "/pages/old"),
            (Method::Patch, "/pages/old"),
            (Method::Patch, "/blocks/old/children"),
        ]
    );
    assert_eq!(requests[1].body.as_ref().unwrap()["erase_content"], true);
}

#[test]
fn without_erase_content_the_old_blocks_are_deleted_one_by_one() {
    let transport = FakeTransport::new(|r, n| match (r.method, r.path.as_str()) {
        (Method::Get, "/pages/old") => ok(page("old", "Ancien")),
        (Method::Patch, "/pages/old")
            if r.body.as_ref().unwrap().get("erase_content").is_some() =>
        {
            Response {
                status: 400,
                body: json!({ "code": "validation_error", "message": "erase_content is not a property" }),
                retry_after: None,
            }
        }
        (Method::Get, p) if p.starts_with("/blocks/old/children") => ok(if n == 0 {
            json!({ "results": [{ "id": "b1" }, { "id": "b2" }], "has_more": false })
        } else {
            json!({ "results": [], "has_more": false })
        }),
        _ => ok(json!({})),
    });
    let (client, _) = client(transport);
    client
        .export(&document(1), "parent-1", Some("old"))
        .unwrap();
    let deleted: Vec<_> = client
        .transport()
        .requests()
        .into_iter()
        .filter(|r| r.method == Method::Delete)
        .map(|r| r.path)
        .collect();
    assert_eq!(deleted, ["/blocks/b1", "/blocks/b2"]);
}

#[test]
fn a_page_moved_to_the_trash_is_created_again() {
    let transport = FakeTransport::new(|r, _| match (r.method, r.path.as_str()) {
        (Method::Get, "/pages/old") => {
            let mut p = page("old", "x");
            p["in_trash"] = json!(true);
            ok(p)
        }
        (Method::Post, "/pages") => ok(page("again", "UI design")),
        _ => ok(json!({})),
    });
    let (client, _) = client(transport);
    let exported = client
        .export(&document(1), "parent-1", Some("old"))
        .unwrap();
    assert_eq!(exported.page_id, "again");
    assert!(!exported.updated);
}

#[test]
fn rate_limits_are_waited_out_and_errors_are_explained() {
    let transport = FakeTransport::new(|r, n| match r.path.as_str() {
        "/users/me" if n < 2 => Response {
            status: 429,
            body: json!({ "code": "rate_limited" }),
            retry_after: Some(3),
        },
        "/users/me" => {
            ok(json!({ "name": "Transcript Anything", "bot": { "workspace_name": "Maison" } }))
        }
        _ => Response {
            status: 401,
            body: json!({ "code": "unauthorized", "message": "API token is invalid." }),
            retry_after: None,
        },
    });
    let (client, waits) = client(transport);
    let me = client.me().unwrap();
    assert_eq!(me.workspace.as_deref(), Some("Maison"));
    let waits = waits.lock().unwrap().clone();
    assert_eq!(
        waits
            .iter()
            .filter(|d| **d == Duration::from_secs(3))
            .count(),
        2
    );
    let err = client.search_pages("").unwrap_err();
    assert_eq!(err, NotionError::Unauthorized);
    assert!(err.to_string().contains("Réglages"));
}

#[test]
fn search_lists_titles_and_skips_trashed_pages() {
    let transport = FakeTransport::new(|_, _| {
        let mut gone = page("p2", "Corbeille");
        gone["in_trash"] = json!(true);
        ok(
            json!({ "results": [page("p1", "Notes de cours"), gone, { "id": "p3", "url": "u", "properties": {} }] }),
        )
    });
    let (client, _) = client(transport);
    let pages = client.search_pages("cours").unwrap();
    assert_eq!(
        pages.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(),
        ["Notes de cours", "Sans titre"]
    );
    let body = client.transport().requests()[0].body.clone().unwrap();
    assert_eq!(body["query"], "cours");
    assert_eq!(body["filter"]["value"], "page");
}

#[test]
fn long_texts_are_split_into_pieces_of_2000_characters() {
    let text = "é".repeat(4500);
    let items = rich_text(&[Span::link(text, "https://example.com")]);
    assert_eq!(items.len(), 3);
    assert_eq!(
        items[0]["text"]["content"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        MAX_TEXT_CHARS
    );
    assert_eq!(items[2]["text"]["link"]["url"], "https://example.com");
    // Never more than 100 items; the last one says something was cut.
    let many: Vec<Span> = (0..150).map(|i| Span::plain(format!("{i} "))).collect();
    let items = rich_text(&many);
    assert_eq!(items.len(), 100);
    assert!(
        items[99]["text"]["content"]
            .as_str()
            .unwrap()
            .ends_with('…')
    );
    // Only web links are kept.
    let items = rich_text(&[Span::link("x", "javascript:alert(1)")]);
    assert!(items[0]["text"].get("link").is_none());
}

fn meeting() -> Transcript {
    let json = json!({
        "id": "m1", "title": "Point budget", "source": { "kind": "meeting" },
        "created_at": "2026-12-10T09:00:00Z", "duration": 120.0,
        "profile": { "kind": "french" },
        "speakers": [
            { "id": 0, "label": "Locuteur 1", "name": "Alice", "track": null },
            { "id": 1, "label": "Locuteur 2", "name": null, "track": null }
        ],
        "segments": [
            { "id": 1, "rev": 1, "state": "sealed", "track": "mic", "speaker": 0,
              "words": [{ "text": "Bonjour", "t0": 1.0, "t1": 1.5, "confidence": null, "lang": null }],
              "stable_len": 1, "edits": [] },
            { "id": 2, "rev": 1, "state": "sealed", "track": "mic", "speaker": 1,
              "words": [{ "text": "Salut", "t0": 75.0, "t1": 75.5, "confidence": null, "lang": null }],
              "stable_len": 1, "edits": [] }
        ],
        "chapters": [],
        "summary": {
            "overview": "Budget 2027.",
            "key_points": ["Hausse de 5 %"],
            "decisions": ["Valider le budget"],
            "actions": [
                { "what": "Envoyer le fichier", "owner": "Alice", "due": "vendredi", "t": 80.0 },
                { "what": "Relire", "owner": null, "due": null, "t": null }
            ],
            "open_questions": ["Quel périmètre ?"]
        }
    });
    serde_json::from_value(json).unwrap()
}

fn headings(doc: &Document) -> Vec<String> {
    doc.blocks
        .iter()
        .map(Block::to_json)
        .filter(|b| b["type"] == "heading_2")
        .map(|b| {
            b["heading_2"]["rich_text"][0]["text"]["content"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn the_report_has_the_summary_then_the_transcript_on_demand() {
    let t = meeting();
    let doc = transcript_report(&t, "10/12/2026", true, &Labels::french());
    assert_eq!(doc.title, "Point budget");
    assert_eq!(
        headings(&doc),
        [
            "Vue d'ensemble",
            "Points clés",
            "Décisions",
            "Actions",
            "Questions ouvertes",
            "Transcription"
        ]
    );
    let text =
        serde_json::to_string(&doc.blocks.iter().map(Block::to_json).collect::<Vec<_>>()).unwrap();
    assert!(text.contains("Compte rendu du 10/12/2026"));
    assert!(text.contains("Envoyer le fichier (responsable : Alice, échéance : vendredi)"));
    assert!(text.contains("\"to_do\""));
    assert!(text.contains("00:01 · Alice"));
    assert!(text.contains("01:15 · Locuteur 2"));
    assert!(text.contains("Salut"));

    let without = transcript_report(&t, "10/12/2026", false, &Labels::english());
    assert_eq!(headings(&without)[0], "Overview");
    assert!(!headings(&without).contains(&"Transcript".to_owned()));
    assert!(
        !serde_json::to_string(
            &without
                .blocks
                .iter()
                .map(Block::to_json)
                .collect::<Vec<_>>()
        )
        .unwrap()
        .contains("Salut")
    );
}
