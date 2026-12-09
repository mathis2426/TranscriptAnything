//! Snapshot tests: each export of the fixture transcript is compared with a
//! file in `tests/snapshots/`. After an intended change, regenerate them with
//! `UPDATE_SNAPSHOTS=1 cargo test -p ta-export` and review the diff.

use std::path::PathBuf;

use ta_core::audio::Track;
use ta_core::edit::{Edit, EditReason};
use ta_core::lang::{Lang, LanguageProfile};
use ta_core::transcript::{
    ActionItem, Chapter, Provenance, Segment, SegmentState, SourceKind, Speaker, SpeakerId,
    Summary, SummarySection, Transcript, Word,
};
use ta_export::{
    ExportLang, ExportOptions, Format, TextLayer, clock, cues, duration_label, export, file_name,
};

/// Words with regular timings from `t0`, 0.375 s apart (binary-exact).
fn words(t0: f64, text: &str) -> Vec<Word> {
    text.split(' ')
        .enumerate()
        .map(|(i, w)| {
            let start = t0 + i as f64 * 0.375;
            let mut word = Word::new(w, start, start + 0.25);
            if [
                "push",
                "feature",
                "deadline",
                "release",
                "candidate",
                "build",
            ]
            .contains(&w)
            {
                word.lang = Some(Lang::En);
            }
            word
        })
        .collect()
}

fn segment(id: u64, speaker: Option<u32>, t0: f64, text: &str, edits: Vec<Edit>) -> Segment {
    let words = words(t0, text);
    Segment {
        id,
        rev: 4,
        state: SegmentState::Sealed,
        track: Track::System,
        speaker: speaker.map(SpeakerId),
        stable_len: words.len(),
        words,
        edits,
    }
}

fn fixture() -> Transcript {
    Transcript {
        id: "tr-fixture".into(),
        title: "Point hebdo : roadmap & budget".into(),
        source: SourceKind::File {
            path: r"C:\Users\léa\Vidéos\point-hebdo.mp4".into(),
        },
        created_at: "2026-12-08T10:05:00Z".into(),
        duration: 2830.0,
        profile: LanguageProfile::FrEnMixed,
        speakers: vec![
            Speaker {
                id: SpeakerId(1),
                label: "Intervenant 1".into(),
                name: Some("Camille".into()),
                track: None,
            },
            Speaker {
                id: SpeakerId(2),
                label: "Intervenant 2".into(),
                name: None,
                track: None,
            },
        ],
        segments: vec![
            segment(
                1,
                Some(1),
                0.0,
                "Bon euh côté roadmap, on doit push la feature d'export avant la deadline du 15. Yanis, tu peux me confirmer que le build Windows est prêt ?",
                vec![Edit::delete(1, 2, EditReason::Filler)],
            ),
            segment(
                2,
                Some(2),
                12.0,
                "Oui, la release candidate passe tous les tests. On se revoit mardi pour la démo.",
                Vec::new(),
            ),
            segment(
                3,
                Some(1),
                21.5,
                "Pour le budget lundi, non pardon, mardi on garde l'enveloppe <actuelle> & on verra.",
                vec![Edit::delete(3, 6, EditReason::SelfRepair)],
            ),
            // Empty segment: skipped everywhere.
            segment(4, None, 30.0, "", Vec::new()),
        ],
        chapters: vec![
            Chapter {
                title: "Roadmap".into(),
                t0: 0.0,
                t1: 21.0,
            },
            Chapter {
                title: "Budget".into(),
                t0: 21.5,
                t1: 2830.0,
            },
        ],
        summary: Some(Summary {
            overview: "L'export sort avant le 15 décembre ; le build Windows est prêt.".into(),
            key_points: vec!["La release candidate passe tous les tests".into()],
            decisions: vec!["Démo déplacée à mardi".into()],
            actions: vec![ActionItem {
                what: "Pousser la feature d'export".into(),
                owner: Some("Camille".into()),
                due: Some("15 déc.".into()),
                t: Some(1.5),
            }],
            open_questions: vec!["Quels chiffres pour réviser le *scope* ?".into()],
            sections: Vec::new(),
        }),
        provenance: None,
    }
}

fn dictation() -> Transcript {
    Transcript {
        id: "tr-dictee".into(),
        title: "Note".into(),
        source: SourceKind::Dictation,
        created_at: "2026-12-09T08:00:00Z".into(),
        duration: 3.0,
        profile: LanguageProfile::French,
        speakers: Vec::new(),
        segments: vec![segment(1, None, 0.0, "Rappeler l'hôtel à 9 h.", Vec::new())],
        chapters: Vec::new(),
        summary: None,
        provenance: None,
    }
}

fn check(name: &str, actual: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(name);
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing snapshot {} (UPDATE_SNAPSHOTS=1)", path.display()));
    // Snapshots may be checked out with CRLF on Windows.
    assert_eq!(
        actual,
        expected.replace("\r\n", "\n"),
        "snapshot {name} differs"
    );
}

#[test]
fn snapshots_fr() {
    let t = fixture();
    let fr = ExportOptions::default();
    check("meeting.md", &export(&t, Format::Markdown, &fr));
    check("meeting.txt", &export(&t, Format::Txt, &fr));
    check("meeting.srt", &export(&t, Format::Srt, &fr));
    check("meeting.vtt", &export(&t, Format::Vtt, &fr));
    check("meeting.json", &export(&t, Format::Json, &fr));
    check("dictation.md", &export(&dictation(), Format::Markdown, &fr));
    check("dictation.srt", &export(&dictation(), Format::Srt, &fr));
}

#[test]
fn snapshots_en_verbatim() {
    let options = ExportOptions {
        layer: TextLayer::Verbatim,
        lang: ExportLang::En,
    };
    check(
        "meeting-en-verbatim.md",
        &export(&fixture(), Format::Markdown, &options),
    );
    check(
        "meeting-en-verbatim.txt",
        &export(&fixture(), Format::Txt, &options),
    );
}

#[test]
fn markdown_shows_the_outline_and_where_the_text_comes_from() {
    let mut t = fixture();
    t.provenance = Some(Provenance::Subtitles {
        engine: ta_core::transcript::SUBTITLES_ENGINE.into(),
        automatic: true,
        lang: "fr".into(),
    });
    let summary = t.summary.as_mut().unwrap();
    summary.sections = vec![
        SummarySection {
            t0: 0.0,
            t1: 600.0,
            title: "Roadmap · export".into(),
            text: "On fait le point sur l'export.".into(),
        },
        SummarySection {
            t0: 600.0,
            t1: 1325.0,
            title: String::new(),
            text: "Le *budget* est revu.".into(),
        },
    ];
    let md = export(&t, Format::Markdown, &ExportOptions::default());
    assert!(
        md.contains("- **Texte :** sous-titres automatiques de YouTube, fr\n"),
        "{md}"
    );
    assert!(
        md.contains(
            "### Déroulé\n\n- `00:00` **Roadmap · export** : On fait le point sur l'export.\n- `10:00` Le \\*budget\\* est revu.\n"
        ),
        "{md}"
    );
    t.provenance = Some(Provenance::Asr {
        model: "parakeet-tdt-0.6b-v3".into(),
    });
    let en = ExportOptions {
        lang: ExportLang::En,
        ..ExportOptions::default()
    };
    let md = export(&t, Format::Markdown, &en);
    assert!(md.contains("- **Text:** local transcription\n"), "{md}");
    assert!(md.contains("### Outline\n"), "{md}");
    let back: Transcript = serde_json::from_str(&export(&t, Format::Json, &en)).unwrap();
    assert_eq!(back, t);
}

#[test]
fn json_reads_back() {
    let t = fixture();
    let back: Transcript =
        serde_json::from_str(&export(&t, Format::Json, &Default::default())).unwrap();
    assert_eq!(back, t);
}

#[test]
fn cues_are_short_ordered_and_follow_the_cleaned_layer() {
    let t = fixture();
    let cues = cues(&t, TextLayer::Clean);
    assert!(cues.len() >= 4, "{cues:#?}");
    for pair in cues.windows(2) {
        assert!(pair[0].t0 <= pair[1].t0);
    }
    for c in &cues {
        assert!(c.text.chars().count() <= 84, "{c:?}");
        assert!(c.t1 - c.t0 <= 7.0 + 1e-9 && c.t1 > c.t0, "{c:?}");
    }
    let all: String = cues
        .iter()
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(!all.contains("euh"));
    assert!(!all.contains("non pardon"));
    assert!(all.contains("feature d'export"));
    // Long segments are cut after a sentence or clause end.
    assert!(cues.iter().any(|c| c.text.ends_with("du 15.")), "{cues:#?}");
    assert!(cues.iter().all(|c| !c.text.starts_with("15.")), "{cues:#?}");
}

#[test]
fn file_names_and_labels() {
    let t = fixture();
    assert_eq!(
        file_name(&t, Format::Markdown),
        "Point hebdo - roadmap & budget.md"
    );
    let mut t2 = t.clone();
    t2.title = " ../ ".into();
    assert_eq!(file_name(&t2, Format::Srt), "transcription.srt");
    t2.title = "   ".into();
    assert_eq!(file_name(&t2, Format::Json), "transcription.json");
    assert_eq!(clock(75.9), "01:15");
    assert_eq!(clock(3725.0), "1:02:05");
    assert_eq!(duration_label(42.0), "42 s");
    assert_eq!(duration_label(2830.0), "47 min");
    assert_eq!(duration_label(3900.0), "1 h 05 min");
    for f in Format::ALL {
        assert!(!f.extension().is_empty() && !f.mime().is_empty() && !f.label().is_empty());
    }
}
