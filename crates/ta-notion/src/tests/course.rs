use ta_core::project::{
    Chapter, ChecklistItem, Compare, ConceptMap, Course, Figure, FigureChoice, Level, Notion,
    ProjectPrefs, SourceLine,
};

use super::*;
use crate::blocks::{MAX_ARRAY, spans_of};

fn chapter(id: &str, level: Level, sources: &[&str]) -> Chapter {
    Chapter {
        id: id.into(),
        title: format!("Chapitre {id}"),
        level,
        score: 0.5,
        takeaway: if level == Level::Bonus {
            String::new()
        } else {
            format!("À retenir {id}.")
        },
        source_ids: sources.iter().map(|s| s.to_string()).collect(),
        principle: "Un **signifiant** (un indice visuel) montre l'usage.".into(),
        example: "Le jeu hors ligne.".into(),
        compare: (level == Level::Essential).then(|| Compare {
            avoid: "Trois boutons identiques.".into(),
            prefer: "Un bouton plein.".into(),
        }),
        actions: vec!["Prévoir 4 états.".into()],
        details: vec!["Étude de 2007.".into()],
        refs: vec![SourceRef {
            source_id: "v".into(),
            anchor: Some(Anchor::Time { t: 388.0 }),
        }],
        moments: vec![],
        figure: (level == Level::Essential).then(|| Figure {
            source_id: "v".into(),
            t: 388.0,
            file: "v-388.jpg".into(),
        }),
    }
}

fn course() -> Course {
    Course {
        tldr: vec![
            "Une app paraît **premium** par ses erreurs.".into(),
            "Deux.".into(),
            "Trois.".into(),
        ],
        map: ConceptMap {
            center: "Qualité perçue".into(),
            notions: vec![
                Notion {
                    label: "Erreurs".into(),
                    chapter: Some("a".into()),
                    essential: true,
                    children: vec!["4 états".into()],
                },
                Notion {
                    label: "Typo".into(),
                    chapter: Some("c".into()),
                    essential: false,
                    children: vec![],
                },
            ],
        },
        chapters: vec![
            chapter("a", Level::Essential, &["v", "d"]),
            chapter("b", Level::Important, &["v"]),
            chapter("c", Level::Bonus, &["v"]),
        ],
        together: "Elles se complètent.".into(),
        checklist: vec![
            ChecklistItem {
                id: "k1".into(),
                text: "Chaque écran a ses 4 états.".into(),
                chapter: Some("a".into()),
                essential: true,
            },
            ChecklistItem {
                id: "k2".into(),
                text: "Deux polices au plus.".into(),
                chapter: Some("c".into()),
                essential: false,
            },
        ],
        sources: vec![SourceLine {
            source_id: "v".into(),
            title: "Premium Apps".into(),
            gist: "Pourquoi les erreurs comptent.".into(),
            duration_s: Some(610.0),
        }],
    }
}

fn sources() -> Vec<ReportSource> {
    vec![ReportSource {
        id: "v".into(),
        title: "Premium Apps".into(),
        url: Some("https://www.youtube.com/watch?v=abc".into()),
    }]
}

fn types(doc: &Document) -> Vec<String> {
    doc.blocks
        .iter()
        .map(|b| b.to_json()["type"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn bold_markers_become_bold_spans() {
    let s = spans_of("Un **mot** et **un autre** puis **rien");
    let bold: Vec<&str> = s
        .iter()
        .filter(|x| x.bold)
        .map(|x| x.text.as_str())
        .collect();
    assert_eq!(bold, ["mot", "un autre"]);
    assert_eq!(s.last().unwrap().text, "rien");
}

#[test]
fn the_course_page_has_callouts_toggles_and_todos() {
    let mut prefs = ProjectPrefs::default();
    prefs.checked.push("k1".into());
    // The user made the « Bon à savoir » chapter essential.
    prefs.levels.insert("c".into(), Level::Essential);
    let doc = course_report(
        "UI UX design",
        &course(),
        &prefs,
        &sources(),
        Some(Path::new("/frames")),
        "10/12/2026",
        &CourseLabels::french(),
    );
    let json: Vec<Value> = doc.blocks.iter().map(Block::to_json).collect();
    let text = serde_json::to_string(&json).unwrap();
    assert_eq!(json[1]["type"], "callout");
    assert_eq!(json[1]["callout"]["icon"]["emoji"], "💡");
    assert!(text.contains("\"bold\":true,\"italic\":false},\"text\":{\"content\":\"premium\"}"));
    // Chapters: the essentials first, the user's choice applied.
    let headings: Vec<String> = json
        .iter()
        .filter(|b| b["type"] == "heading_2")
        .map(|b| {
            b["heading_2"]["rich_text"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["text"]["content"].as_str().unwrap())
                .collect()
        })
        .collect();
    assert_eq!(
        headings,
        [
            "Carte des notions",
            "1. Chapitre a  ·  ⭐ Essentiel",
            "2. Chapitre c  ·  ⭐ Essentiel",
            "3. Chapitre b  ·  🔷 Important",
            "Ce que les sources disent ensemble",
            "Checklist pour passer à l'action",
            "Sources",
        ]
    );
    assert!(text.contains("Dit par les 2 sources"));
    assert!(text.contains("Typo ★"), "the map follows the user's level");
    assert!(text.contains("▶ Premium Apps · 6:28"));
    assert!(text.contains("https://www.youtube.com/watch?v=abc&t=388s"));
    let todos: Vec<&Value> = json.iter().filter(|b| b["type"] == "to_do").collect();
    assert_eq!(todos.len(), 2);
    assert_eq!(todos[0]["to_do"]["checked"], true);
    assert_eq!(todos[1]["to_do"]["rich_text"][0]["text"]["content"], "★ ");
    let toggle = json.iter().find(|b| b["type"] == "toggle").unwrap();
    assert_eq!(
        toggle["toggle"]["children"][0]["bulleted_list_item"]["rich_text"][0]["text"]["content"],
        "Étude de 2007."
    );
    let t = types(&doc);
    assert_eq!(t.iter().filter(|x| *x == "callout").count(), 1 + 3 + 1);
    // The image is not uploaded yet: its caption stands alone.
    assert!(matches!(
        doc.blocks.iter().find(|b| matches!(b, Block::Image { .. })),
        Some(Block::Image { source: ImageSource::File(p), .. }) if p == Path::new("/frames/v-388.jpg")
    ));
    assert!(text.contains("Capture de « Premium Apps » à 6:28"));
    assert!(text.contains(" 10 min"));
}

#[test]
fn removed_images_and_long_texts_respect_the_limits() {
    let mut c = course();
    c.chapters[0].principle = "x".repeat(MAX_TEXT_CHARS * 2 + 10);
    c.chapters[0].details = (0..150).map(|i| format!("d{i}")).collect();
    let mut prefs = ProjectPrefs::default();
    prefs.figures.insert("a".into(), FigureChoice::Removed);
    let doc = course_report(
        "P",
        &c,
        &prefs,
        &sources(),
        Some(Path::new("/f")),
        "",
        &CourseLabels::english(),
    );
    assert!(!doc.blocks.iter().any(|b| matches!(b, Block::Image { .. })));
    let json: Vec<Value> = doc.blocks.iter().map(Block::to_json).collect();
    let principle = json
        .iter()
        .find(|b| b["paragraph"]["rich_text"][0]["text"]["content"] == "The principle. ")
        .unwrap();
    // Label + three pieces of at most 2000 characters.
    assert_eq!(
        principle["paragraph"]["rich_text"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    let toggle = json.iter().find(|b| b["type"] == "toggle").unwrap();
    assert_eq!(
        toggle["toggle"]["children"].as_array().unwrap().len(),
        MAX_ARRAY
    );
}

#[test]
fn images_are_uploaded_before_the_page_is_written() {
    let dir = std::env::temp_dir().join(format!("ta-notion-frames-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("v-388.jpg"), [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    let transport = FakeTransport::new(|r, _| match r.path.as_str() {
        "/file_uploads" => ok(json!({ "id": "up-1", "status": "pending" })),
        "/file_uploads/up-1/send" => ok(json!({ "id": "up-1", "status": "uploaded" })),
        "/pages" => ok(page("new", "P")),
        _ => ok(json!({})),
    });
    let (c, _) = client(transport);
    let doc = course_report(
        "P",
        &course(),
        &ProjectPrefs::default(),
        &sources(),
        Some(&dir),
        "",
        &CourseLabels::french(),
    );
    c.export(&doc, "parent", None).unwrap();
    let requests = c.transport().requests();
    let paths: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        &paths[..3],
        ["/file_uploads", "/file_uploads/up-1/send", "/pages"]
    );
    let send = &requests[1];
    let upload = send.upload.as_ref().unwrap();
    assert_eq!(
        (upload.file_name.as_str(), upload.content_type.as_str()),
        ("v-388.jpg", "image/jpeg")
    );
    assert!(send.body.is_none());
    let created = requests[2].body.as_ref().unwrap();
    let image = created["children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["type"] == "image")
        .unwrap();
    assert_eq!(image["image"]["file_upload"]["id"], "up-1");

    // A refused upload keeps the caption only, and the page is still sent.
    let transport = FakeTransport::new(|r, _| match r.path.as_str() {
        "/file_uploads" => Response {
            status: 400,
            body: json!({ "message": "nope" }),
            retry_after: None,
        },
        "/pages" => ok(page("new", "P")),
        _ => ok(json!({})),
    });
    let (c, _) = client(transport);
    c.export(&doc, "parent", None).unwrap();
    let requests = c.transport().requests();
    let body = requests.last().unwrap().body.as_ref().unwrap().to_string();
    assert!(!body.contains("file_upload"));
    assert!(body.contains("Capture de"));
    let _ = std::fs::remove_dir_all(&dir);
}
