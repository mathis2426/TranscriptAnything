use ta_core::project::{Anchor, KeyPoint, ProjectSynthesis, SourceDigest, SourceRef, Theme};

use super::*;

fn store() -> Store {
    Store::open_in_memory().unwrap()
}

fn pdf() -> NewDocument {
    NewDocument {
        title: "Guide des grilles".into(),
        kind: DocumentKind::Pdf,
        origin: "/tmp/grilles.pdf".into(),
        page_count: Some(2),
        chunks: vec![
            DocumentChunk {
                anchor: Some(Anchor::Page { page: 1 }),
                text: "La grille à douze colonnes structure la mise en page.".into(),
            },
            DocumentChunk {
                anchor: Some(Anchor::Page { page: 2 }),
                text: "Le contraste des couleurs améliore la lisibilité.".into(),
            },
        ],
    }
}

fn theme(source: &str, title: &str) -> Theme {
    Theme {
        title: title.into(),
        summary: String::new(),
        points: vec![KeyPoint {
            text: format!("{title} compte"),
            refs: vec![SourceRef {
                source_id: source.into(),
                anchor: Some(Anchor::Time { t: 12.0 }),
            }],
        }],
    }
}

#[test]
fn documents_are_stored_with_anchors_and_searchable_without_accents() {
    let s = store();
    let doc = s.save_document(&pdf()).unwrap();
    assert_eq!(doc.kind, DocumentKind::Pdf);
    assert_eq!(doc.page_count, Some(2));
    assert!(doc.char_count > 50);
    assert!(!doc.has_digest);

    let stored = s.document(&doc.id).unwrap().unwrap();
    assert_eq!(stored.chunks, pdf().chunks);

    let hits = s.search_documents("lisibilite", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].anchor, Some(Anchor::Page { page: 2 }));
    assert_eq!(hits[0].chunk_idx, 1);
    assert!(!hits[0].highlights.is_empty());

    let digest = SourceDigest {
        overview: "Grilles et couleurs.".into(),
        notes: vec![],
    };
    s.set_document_digest(&doc.id, Some(&digest)).unwrap();
    assert_eq!(s.document(&doc.id).unwrap().unwrap().digest, Some(digest));

    assert!(s.delete_document(&doc.id).unwrap());
    assert!(s.search_documents("lisibilite", 10).unwrap().is_empty());
}

#[test]
fn project_life_cycle() {
    let s = store();
    let p = s.create_project("  UI design ").unwrap();
    assert_eq!(p.title, "UI design");
    assert!(matches!(s.create_project("  "), Err(Error::EmptyTitle)));

    let video = s
        .add_project_source(
            &p.id,
            &SourceInput::Youtube {
                url: "https://youtu.be/abc".into(),
            },
            "https://youtu.be/abc",
        )
        .unwrap();
    let doc_source = s
        .add_project_source(
            &p.id,
            &SourceInput::Document {
                path: "/tmp/grilles.pdf".into(),
            },
            "grilles.pdf",
        )
        .unwrap();
    assert_eq!(video.status, SourceStatus::Queued);
    assert_eq!(s.next_queued_source().unwrap().unwrap().id, video.id);

    // The video goes through the queue.
    s.set_source_status(&video.id, SourceStatus::Transcribing, Some("ignored"))
        .unwrap();
    s.link_source_transcript(&video.id, "tr-1").unwrap();
    s.set_source_title(&video.id, "Les grilles en UI").unwrap();
    s.set_source_themes(&video.id, Some(&[theme(&video.id, "Grilles")]))
        .unwrap();
    let v = s
        .set_source_status(&video.id, SourceStatus::Ready, None)
        .unwrap();
    assert_eq!(v.error, None);
    assert!(v.has_themes);
    assert_eq!(v.transcript_id.as_deref(), Some("tr-1"));
    assert_eq!(s.next_queued_source().unwrap().unwrap().id, doc_source.id);

    // The document fails.
    let doc = s.save_document(&pdf()).unwrap();
    s.link_source_document(&doc_source.id, &doc.id).unwrap();
    let failed = s
        .set_source_status(&doc_source.id, SourceStatus::Error, Some("illisible"))
        .unwrap();
    assert_eq!(failed.error.as_deref(), Some("illisible"));
    assert_eq!(s.next_queued_source().unwrap(), None);

    // Nothing in the queue any more: the synthesis is due.
    assert_eq!(s.stale_projects().unwrap(), vec![p.id.clone()]);
    let themes = s.project_themes(&p.id).unwrap();
    assert_eq!(themes.len(), 1);
    assert_eq!(themes[0].1[0].title, "Grilles");

    let synthesis = ProjectSynthesis {
        overview: "Vue d'ensemble".into(),
        themes: themes[0].1.clone(),
        generated_at: "2026-12-10T10:00:00Z".into(),
        source_ids: vec![video.id.clone()],
        ..ProjectSynthesis::default()
    };
    let item = s.set_project_synthesis(&p.id, Some(&synthesis)).unwrap();
    assert!(item.has_synthesis);
    assert_eq!((item.source_count, item.ready_count), (2, 1));
    assert!(s.stale_projects().unwrap().is_empty());

    let detail = s.project(&p.id).unwrap().unwrap();
    assert!(!detail.stale);
    assert_eq!(detail.synthesis, Some(synthesis));
    assert_eq!(
        detail.sources.iter().map(|x| &x.id).collect::<Vec<_>>(),
        [&video.id, &doc_source.id]
    );

    // Removing a source deletes its document and makes the report stale.
    assert!(s.remove_project_source(&doc_source.id).unwrap());
    assert!(s.document(&doc.id).unwrap().is_none());
    assert!(s.project(&p.id).unwrap().unwrap().stale);

    let renamed = s.rename_project(&p.id, "Design d'interface").unwrap();
    assert_eq!(renamed.title, "Design d'interface");
    assert_eq!(s.list_projects().unwrap().len(), 1);
    assert!(s.delete_project(&p.id).unwrap());
    assert!(s.project(&p.id).unwrap().is_none());
    assert!(s.project_source(&video.id).unwrap().is_none());
}

#[test]
fn interrupted_sources_go_back_to_the_queue() {
    let s = store();
    let p = s.create_project("P").unwrap();
    let a = s
        .add_project_source(
            &p.id,
            &SourceInput::Web {
                url: "https://example.org".into(),
            },
            "example.org",
        )
        .unwrap();
    s.set_source_status(&a.id, SourceStatus::Summarizing, None)
        .unwrap();
    assert_eq!(s.next_queued_source().unwrap(), None);
    assert_eq!(s.requeue_interrupted_sources().unwrap(), 1);
    assert_eq!(s.next_queued_source().unwrap().unwrap().id, a.id);
    assert!(matches!(
        s.add_project_source("nope", &SourceInput::Web { url: "x".into() }, "x"),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn extracts_and_prefs_are_kept_apart_from_the_synthesis() {
    use ta_core::project::{FigureChoice, Idea, Level, SourceExtract};
    let s = store();
    let p = s.create_project("P").unwrap();
    let a = s
        .add_project_source(
            &p.id,
            &SourceInput::Youtube {
                url: "https://youtu.be/abc".into(),
            },
            "Vidéo",
        )
        .unwrap();
    s.set_source_status(&a.id, SourceStatus::Ready, None)
        .unwrap();
    // Older sources only have themes.
    s.set_source_themes(&a.id, Some(&[theme(&a.id, "Grilles")]))
        .unwrap();
    let m = s.project_material(&p.id).unwrap();
    assert_eq!((m.len(), m[0].extract.is_none()), (1, true));
    let extract = SourceExtract {
        overview: "o".into(),
        ideas: vec![Idea {
            text: "Une grille aligne.".into(),
            topic: "Grilles".into(),
            emphasis: 3,
            core: true,
            example: String::new(),
            actions: vec![],
            terms: vec![],
            anchors: vec![Anchor::Time { t: 12.0 }],
        }],
    };
    s.set_project_synthesis(&p.id, Some(&ProjectSynthesis::default()))
        .unwrap();
    s.set_source_extract(&a.id, Some(&extract)).unwrap();
    assert_eq!(s.source_extract(&a.id).unwrap(), Some(extract.clone()));
    assert_eq!(s.project_material(&p.id).unwrap()[0].extract, Some(extract));
    // A new extract means a new synthesis.
    assert_eq!(s.stale_projects().unwrap(), vec![p.id.clone()]);
    s.set_project_synthesis(&p.id, Some(&ProjectSynthesis::default()))
        .unwrap();

    // The user's choices do not make the synthesis stale.
    let prefs = s
        .update_project_prefs(&p.id, |p| {
            p.levels.insert("c1".into(), Level::Bonus);
            p.checked.push("k1".into());
            p.figures.insert("c1".into(), FigureChoice::Removed);
            p.model = Some("quality".into());
        })
        .unwrap();
    assert!(s.stale_projects().unwrap().is_empty());
    let detail = s.project(&p.id).unwrap().unwrap();
    assert_eq!(detail.prefs, prefs);
    assert_eq!(
        s.project_prefs(&p.id).unwrap().model.as_deref(),
        Some("quality")
    );
    assert!(matches!(s.project_prefs("nope"), Err(Error::NotFound(_))));
}
