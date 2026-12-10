use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use ta_core::project::{Anchor, KeyPoint, OutlineItem, ProjectSynthesis, SourceRef, Theme};

use crate::blocks::{MAX_TEXT_CHARS, rich_text};
use crate::*;
use std::path::Path;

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

#[test]
fn youtube_links_start_at_the_cited_second() {
    assert_eq!(
        youtube_at("https://www.youtube.com/watch?v=abc&t=10s", 95.8),
        "https://www.youtube.com/watch?v=abc&t=95s"
    );
    assert_eq!(
        youtube_at("https://youtu.be/abc", 3.0),
        "https://youtu.be/abc?t=3s"
    );
}

#[test]
fn the_report_cites_its_sources_with_links_and_places() {
    let synthesis = ProjectSynthesis {
        overview: "Deux sources sur la mise en page.".into(),
        themes: vec![Theme {
            title: "Grilles".into(),
            summary: "Aligner les éléments.".into(),
            points: vec![KeyPoint {
                text: "Utiliser une grille de 8 px.".into(),
                refs: vec![
                    SourceRef {
                        source_id: "v".into(),
                        anchor: Some(Anchor::Time { t: 754.0 }),
                    },
                    SourceRef {
                        source_id: "d".into(),
                        anchor: Some(Anchor::Page { page: 3 }),
                    },
                ],
            }],
        }],
        outline: vec![OutlineItem {
            title: "Introduction".into(),
            points: vec!["Pourquoi une grille".into()],
        }],
        generated_at: "2026-12-10T10:00:00Z".into(),
        source_ids: vec!["v".into(), "d".into()],
        fallback: false,
        course: None,
    };
    let sources = [
        ReportSource {
            id: "v".into(),
            title: "Les grilles en UI".into(),
            url: Some("https://www.youtube.com/watch?v=abc".into()),
        },
        ReportSource {
            id: "d".into(),
            title: "charte.pdf".into(),
            url: None,
        },
        ReportSource {
            id: "unused".into(),
            title: "Pas cité".into(),
            url: None,
        },
    ];
    let doc = project_report(
        "UI design",
        &synthesis,
        &sources,
        "10/12/2026",
        &Labels::french(),
    );
    assert_eq!(doc.title, "UI design");
    let json: Vec<Value> = doc.blocks.iter().map(Block::to_json).collect();
    let text = serde_json::to_string(&json).unwrap();
    assert!(text.contains("Synthèse de 2 source(s)"));
    assert!(text.contains("https://www.youtube.com/watch?v=abc&t=754s"));
    assert!(text.contains("Les grilles en UI · 12:34"));
    assert!(text.contains("charte.pdf · p. 3"));
    assert!(!text.contains("Pas cité"));
    let outline = json
        .iter()
        .find(|b| b["type"] == "numbered_list_item")
        .unwrap();
    assert_eq!(
        outline["numbered_list_item"]["children"][0]["bulleted_list_item"]["rich_text"][0]["text"]
            ["content"],
        "Pourquoi une grille"
    );
    let headings: Vec<_> = json
        .iter()
        .filter(|b| b["type"] == "heading_2")
        .map(|b| {
            b["heading_2"]["rich_text"][0]["text"]["content"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(headings, ["Vue d'ensemble", "Thèmes", "Trame", "Sources"]);
}

mod course;
