use ta_core::audio::Track;
use ta_core::edit::{Edit, EditReason};
use ta_core::lang::LanguageProfile;
use ta_core::transcript::{
    ActionItem, Chapter, Provenance, Segment, SegmentState, SourceKind, Speaker, SpeakerId,
    Summary, SummarySection, Transcript, Word,
};

use super::*;

fn segment(id: u64, speaker: Option<u32>, t0: f64, text: &str) -> Segment {
    let words: Vec<Word> = text
        .split(' ')
        .enumerate()
        .map(|(i, w)| {
            // Binary-exact times: serde_json (without `float_roundtrip`) may
            // read other values back one ulp away.
            let start = t0 + i as f64 * 0.5;
            Word::new(w, start, start + 0.375)
        })
        .collect();
    Segment {
        id,
        rev: 3,
        state: SegmentState::Sealed,
        track: Track::Mic,
        speaker: speaker.map(SpeakerId),
        stable_len: words.len(),
        words,
        edits: Vec::new(),
    }
}

fn meeting(id: &str, title: &str, created_at: &str) -> Transcript {
    let mut first = segment(
        1,
        Some(1),
        0.0,
        "Bon euh côté roadmap on doit push la feature d'export avant la deadline",
    );
    // "euh" removed in the cleaned layer.
    first.edits = vec![Edit::delete(1, 2, EditReason::Filler)];
    Transcript {
        id: id.into(),
        title: title.into(),
        source: SourceKind::Meeting,
        created_at: created_at.into(),
        duration: 2820.0,
        profile: LanguageProfile::FrEnMixed,
        speakers: vec![
            Speaker {
                id: SpeakerId(1),
                label: "Speaker 1".into(),
                name: Some("Camille".into()),
                track: Some(Track::Mic),
            },
            Speaker {
                id: SpeakerId(2),
                label: "Speaker 2".into(),
                name: None,
                track: None,
            },
        ],
        segments: vec![
            first,
            segment(
                2,
                Some(2),
                6.0,
                "Oui la release candidate passe tous les tests. Réunion de démo mardi à l'hôtel",
            ),
            segment(3, Some(1), 14.0, "Parfait, l'été sera calme."),
        ],
        chapters: vec![Chapter {
            title: "Roadmap".into(),
            t0: 0.0,
            t1: 14.0,
        }],
        summary: Some(Summary {
            overview: "L'export sort avant le 15.".into(),
            key_points: vec!["Build Windows prêt".into()],
            decisions: vec!["Démo mardi".into()],
            actions: vec![ActionItem {
                what: "Pousser l'export".into(),
                owner: Some("Camille".into()),
                due: Some("15 déc.".into()),
                t: Some(0.0),
            }],
            open_questions: Vec::new(),
            sections: Vec::new(),
        }),
        provenance: None,
    }
}

fn dictation(id: &str, created_at: &str, text: &str) -> Transcript {
    Transcript {
        id: id.into(),
        title: "Dictée".into(),
        source: SourceKind::Dictation,
        created_at: created_at.into(),
        duration: 4.0,
        profile: LanguageProfile::French,
        speakers: Vec::new(),
        segments: vec![segment(1, None, 0.0, text)],
        chapters: Vec::new(),
        summary: None,
        provenance: None,
    }
}

fn temp_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("library.sqlite3")).unwrap();
    (dir, store)
}

fn highlighted(text: &str, h: &Highlight) -> String {
    text.chars().skip(h.start).take(h.end - h.start).collect()
}

#[test]
fn migrations_apply_once_and_use_wal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/library.sqlite3");
    {
        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let mode: String = store
            .conn()
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        store
            .save(
                &meeting("m1", "Point hebdo", "2026-12-08T10:00:00Z"),
                Origin::Meeting,
            )
            .unwrap();
    }
    // Re-opening keeps the data and does not re-run anything.
    let store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert!(store.get("m1").unwrap().is_some());
}

#[test]
fn refuses_a_newer_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite3");
    drop(Store::open(&path).unwrap());
    {
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
    }
    assert!(matches!(
        Store::open(&path),
        Err(Error::FutureSchema { found, .. }) if found == SCHEMA_VERSION + 1
    ));
}

#[test]
fn round_trip_keeps_everything() {
    let (_dir, store) = temp_store();
    let t = meeting("m1", "Point hebdo produit", "2026-12-08T10:00:00+01:00");
    let item = store.save(&t, Origin::Meeting).unwrap();
    assert_eq!(item.origin, Origin::Meeting);
    assert_eq!(item.segment_count, 3);
    assert_eq!(item.speaker_count, 2);
    assert!(item.has_summary);
    assert!(!item.has_audio);
    // Cleaned layer: the filler is gone from the preview.
    assert!(
        item.preview.starts_with("Bon côté roadmap"),
        "{}",
        item.preview
    );

    let stored = store.get("m1").unwrap().unwrap();
    assert_eq!(stored.transcript, t);
    assert_eq!(stored.item, item);
    assert_eq!(stored.audio_path, None);
    assert!(store.get("nope").unwrap().is_none());
}

#[test]
fn saving_again_replaces_the_entry() {
    let (_dir, store) = temp_store();
    let mut t = meeting("m1", "Point hebdo", "2026-12-08T10:00:00Z");
    store.save(&t, Origin::Meeting).unwrap();
    t.segments.truncate(1);
    t.title = "Point hebdo (v2)".into();
    store.save(&t, Origin::Meeting).unwrap();
    let page = store.list(&ListQuery::default()).unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].title, "Point hebdo (v2)");
    assert_eq!(
        store.get("m1").unwrap().unwrap().transcript.segments.len(),
        1
    );
    // The old segments left the index.
    assert!(
        store
            .search(&SearchQuery::new("release"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn list_pages_sorts_and_filters() {
    let (_dir, store) = temp_store();
    store
        .save(
            &meeting("m1", "Zèbre", "2026-12-01T10:00:00Z"),
            Origin::Meeting,
        )
        .unwrap();
    store
        .save(
            &dictation("d1", "2026-12-03T10:00:00Z", "une note"),
            Origin::Dictation,
        )
        .unwrap();
    store
        .save(
            &dictation("d2", "2026-12-02T10:00:00Z", "autre note"),
            Origin::Dictation,
        )
        .unwrap();
    let mut imported = meeting("i1", "Atlas", "2026-12-04T10:00:00Z");
    imported.source = SourceKind::File {
        path: "C:\\reunions\\atlas.mp4".into(),
    };
    store
        .save(&imported, Origin::of_source(&imported.source))
        .unwrap();

    fn ids(page: &Page) -> Vec<&str> {
        page.items.iter().map(|i| i.id.as_str()).collect()
    }
    let all = store.list(&ListQuery::default()).unwrap();
    assert_eq!(ids(&all), ["i1", "d1", "d2", "m1"]);
    assert_eq!(
        all.counts,
        OriginCounts {
            all: 4,
            dictation: 2,
            import: 1,
            meeting: 1
        }
    );

    let page = store
        .list(&ListQuery {
            limit: 2,
            offset: 1,
            ..ListQuery::default()
        })
        .unwrap();
    assert_eq!((ids(&page), page.total), (vec!["d1", "d2"], 4));

    let dictations = store
        .list(&ListQuery {
            origin: Some(Origin::Dictation),
            sort: SortOrder::Oldest,
            ..ListQuery::default()
        })
        .unwrap();
    assert_eq!((ids(&dictations), dictations.total), (vec!["d2", "d1"], 2));
    assert_eq!(dictations.counts.all, 4);

    let by_title = store
        .list(&ListQuery {
            sort: SortOrder::Title,
            ..ListQuery::default()
        })
        .unwrap();
    assert_eq!(ids(&by_title)[0], "i1");
    let longest = store
        .list(&ListQuery {
            sort: SortOrder::Longest,
            ..ListQuery::default()
        })
        .unwrap();
    assert_eq!(ids(&longest).last(), Some(&"d2"));
}

#[test]
fn search_ignores_accents_and_case() {
    let (_dir, store) = temp_store();
    store
        .save(
            &meeting("m1", "Point hebdo", "2026-12-08T10:00:00Z"),
            Origin::Meeting,
        )
        .unwrap();
    store
        .save(
            &dictation("d1", "2026-12-09T10:00:00Z", "Rappeler la banque demain"),
            Origin::Dictation,
        )
        .unwrap();

    for query in ["reunion", "RÉUNION", "réunion", "hotel", "ete", "ÉTÉ"] {
        let results = store.search(&SearchQuery::new(query)).unwrap();
        assert_eq!(results.len(), 1, "{query}");
        assert_eq!(results[0].item.id, "m1");
    }

    // Prefix match, highlighted in the snippet (character offsets).
    let results = store.search(&SearchQuery::new("reu demo")).unwrap();
    assert_eq!(results.len(), 1);
    let hit = &results[0].hits[0];
    assert_eq!(hit.index, 1);
    assert_eq!(hit.speaker, Some(SpeakerId(2)));
    assert_eq!(hit.t0, Some(6.0));
    let marked: Vec<String> = hit
        .highlights
        .iter()
        .map(|h| highlighted(&hit.snippet, h))
        .collect();
    assert_eq!(marked, ["Réunion", "démo"]);

    // Code-switching: English words are searchable too.
    let results = store.search(&SearchQuery::new("deadline")).unwrap();
    assert_eq!(results[0].hit_count, 1);
    // The removed filler is not indexed (cleaned layer).
    assert!(store.search(&SearchQuery::new("euh")).unwrap().is_empty());
    // Nothing searchable.
    assert!(store.search(&SearchQuery::new(" - ")).unwrap().is_empty());
    // FTS5 syntax is taken literally, never an error.
    assert!(store.search(&SearchQuery::new("NEAR( \"a")).is_ok());
}

#[test]
fn search_titles_and_filters() {
    let (_dir, store) = temp_store();
    store
        .save(
            &meeting("m1", "Entretien client Atlas", "2026-12-08T10:00:00Z"),
            Origin::Meeting,
        )
        .unwrap();
    store
        .save(
            &dictation("d1", "2026-12-09T10:00:00Z", "Préparer l'entretien client"),
            Origin::Dictation,
        )
        .unwrap();
    let results = store.search(&SearchQuery::new("entretien")).unwrap();
    // The title match ranks first.
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].item.id, "m1");
    assert_eq!(results[0].hit_count, 0);
    let h = results[0].title_highlights[0];
    assert_eq!(highlighted(&results[0].item.title, &h), "Entretien");
    assert_eq!(results[1].item.id, "d1");
    assert!(results[1].title_highlights.is_empty());

    let only = store
        .search(&SearchQuery {
            origin: Some(Origin::Dictation),
            ..SearchQuery::new("entretien")
        })
        .unwrap();
    assert_eq!(only.len(), 1);
    assert_eq!(only[0].item.id, "d1");

    // A renamed title is searchable under its new name only.
    store.rename("m1", "  Revue trimestrielle ").unwrap();
    assert_eq!(
        store.item("m1").unwrap().unwrap().title,
        "Revue trimestrielle"
    );
    assert_eq!(
        store
            .search(&SearchQuery::new("trimestrielle"))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(store.search(&SearchQuery::new("atlas")).unwrap().len(), 0);
}

#[test]
fn rename_errors() {
    let (_dir, store) = temp_store();
    store
        .save(
            &dictation("d1", "2026-12-09T10:00:00Z", "texte"),
            Origin::Dictation,
        )
        .unwrap();
    assert!(matches!(store.rename("d1", "  "), Err(Error::EmptyTitle)));
    assert!(matches!(
        store.rename("zz", "Titre"),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn delete_removes_rows_index_and_owned_audio() {
    let dir = tempfile::tempdir().unwrap();
    let audio_dir = dir.path().join("audio");
    std::fs::create_dir_all(&audio_dir).unwrap();
    let store = Store::open(&dir.path().join("library.sqlite3"))
        .unwrap()
        .with_audio_dir(&audio_dir);

    store
        .save(
            &meeting("m1", "Point hebdo", "2026-12-08T10:00:00Z"),
            Origin::Meeting,
        )
        .unwrap();
    let owned = audio_dir.join("m1.opus");
    std::fs::write(&owned, b"secret audio").unwrap();
    store.set_audio_path("m1", Some(&owned)).unwrap();
    assert!(store.item("m1").unwrap().unwrap().has_audio);

    // A user file referenced from outside the audio directory is never erased.
    store
        .save(
            &dictation("d1", "2026-12-09T10:00:00Z", "garder"),
            Origin::Dictation,
        )
        .unwrap();
    let foreign = dir.path().join("my-recording.wav");
    std::fs::write(&foreign, b"user file").unwrap();
    store.set_audio_path("d1", Some(&foreign)).unwrap();

    let outcome = store.delete("m1").unwrap();
    assert_eq!(
        outcome,
        DeleteOutcome {
            deleted: true,
            audio_removed: true
        }
    );
    assert!(!owned.exists());
    assert!(store.get("m1").unwrap().is_none());
    assert!(
        store
            .search(&SearchQuery::new("roadmap"))
            .unwrap()
            .is_empty()
    );
    assert!(store.search(&SearchQuery::new("hebdo")).unwrap().is_empty());
    let rows: i64 = store
        .conn()
        .query_row("SELECT COUNT(*) FROM segments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);

    let outcome = store.delete("d1").unwrap();
    assert!(outcome.deleted && !outcome.audio_removed);
    assert!(foreign.exists());

    assert!(!store.delete("m1").unwrap().deleted);
    assert!(matches!(
        store.set_audio_path("m1", None),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn deleted_text_is_not_left_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite3");
    let store = Store::open(&path).unwrap();
    let secret = "Zanzibarcodesecret";
    store
        .save(
            &dictation("d1", "2026-12-09T10:00:00Z", secret),
            Origin::Dictation,
        )
        .unwrap();
    store.delete("d1").unwrap();
    drop(store);
    for file in [path.clone(), path.with_extension("sqlite3-wal")] {
        if let Ok(bytes) = std::fs::read(&file) {
            let found = bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
            assert!(!found, "{} still holds the deleted text", file.display());
        }
    }
}

#[test]
fn store_is_shareable_between_threads() {
    fn assert_sync<T: Send + Sync>() {}
    assert_sync::<Store>();
    let (_dir, store) = temp_store();
    let store = std::sync::Arc::new(store);
    let handles: Vec<_> = (0..4)
        .map(|n| {
            let store = std::sync::Arc::clone(&store);
            std::thread::spawn(move || {
                let id = format!("d{n}");
                store
                    .save(
                        &dictation(&id, "2026-12-09T10:00:00Z", "fil"),
                        Origin::Dictation,
                    )
                    .unwrap();
                store.list(&ListQuery::default()).unwrap();
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(store.list(&ListQuery::default()).unwrap().total, 4);
}

#[test]
fn ids_are_unique() {
    let ids: std::collections::HashSet<String> = (0..1000).map(|_| new_transcript_id()).collect();
    assert_eq!(ids.len(), 1000);
}

#[test]
fn origin_of_source() {
    assert_eq!(Origin::of_source(&SourceKind::Meeting), Origin::Meeting);
    assert_eq!(Origin::of_source(&SourceKind::Dictation), Origin::Dictation);
    assert_eq!(
        Origin::of_source(&SourceKind::File {
            path: "/tmp/a.mp3".into()
        }),
        Origin::Import
    );
    assert_eq!(
        serde_json::to_string(&Origin::Dictation).unwrap(),
        r#""dictation""#
    );
}

#[test]
fn provenance_and_summary_are_kept() {
    let (_dir, store) = temp_store();
    let mut t = dictation("y1", "2026-12-09T10:00:00Z", "Bonjour à tous");
    t.provenance = Some(Provenance::Asr {
        model: "parakeet-tdt-0.6b-v3".into(),
    });
    let item = store.save(&t, Origin::Import).unwrap();
    assert!(!item.has_summary);
    assert_eq!(store.get("y1").unwrap().unwrap().transcript, t);

    let summary = Summary {
        overview: "Une salutation.".into(),
        key_points: vec!["Bonjour".into()],
        sections: vec![SummarySection {
            t0: 0.0,
            t1: 1.5,
            title: "Accueil".into(),
            text: "On se salue.".into(),
        }],
        ..Summary::default()
    };
    let item = store.set_summary("y1", Some(&summary)).unwrap();
    assert!(item.has_summary);
    let stored = store.get("y1").unwrap().unwrap();
    assert_eq!(stored.transcript.summary.as_ref(), Some(&summary));
    // The rest of the entry is untouched.
    assert_eq!(stored.transcript.segments, t.segments);
    assert_eq!(stored.transcript.provenance, t.provenance);

    let item = store.set_summary("y1", None).unwrap();
    assert!(!item.has_summary);
    assert!(matches!(
        store.set_summary("nope", Some(&summary)),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn a_version_1_library_is_migrated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite3");
    {
        // A library written by the first release: no provenance column.
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(schema::MIGRATIONS[0]).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    let t = dictation("d1", "2026-12-09T10:00:00Z", "Bonjour");
    store.save(&t, Origin::Dictation).unwrap();
    assert_eq!(
        store.get("d1").unwrap().unwrap().transcript.provenance,
        None
    );
}

#[test]
fn a_version_4_library_loses_the_project_tables() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite3");
    {
        let conn = Connection::open(&path).unwrap();
        for (i, sql) in schema::MIGRATIONS.iter().take(4).enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", (i + 1) as u32)
                .unwrap();
        }
        conn.execute(
            "INSERT INTO projects (id, title, created_at, created_ms, updated_ms) \
             VALUES ('p1', 'Cours', '2026-12-01T00:00:00Z', 0, 0)",
            [],
        )
        .unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    let conn = Connection::open(&path).unwrap();
    let left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'project%' \
             OR name LIKE 'document%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
    let t = dictation("d1", "2026-12-09T10:00:00Z", "Bonjour");
    store.save(&t, Origin::Dictation).unwrap();
}
