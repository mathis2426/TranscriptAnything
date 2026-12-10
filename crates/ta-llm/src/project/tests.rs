use ta_core::testing::FakeLlm;
use ta_core::transcript::{ActionItem, SummarySection};

use super::*;

fn no_progress() -> impl FnMut(ProjectProgress) {
    |_| {}
}

fn source(id: &str, title: &str, themes: &[(&str, &[(&str, f64)])]) -> SourceThemes {
    SourceThemes {
        source_id: id.into(),
        title: title.into(),
        themes: themes
            .iter()
            .map(|(t, points)| Theme {
                title: (*t).into(),
                summary: String::new(),
                points: points
                    .iter()
                    .map(|(p, at)| KeyPoint {
                        text: (*p).into(),
                        refs: vec![SourceRef {
                            source_id: id.into(),
                            anchor: Some(Anchor::Time { t: *at }),
                        }],
                    })
                    .collect(),
            })
            .collect(),
    }
}

#[test]
fn a_summary_becomes_timed_notes() {
    let summary = Summary {
        overview: "Vidéo sur les grilles.".into(),
        key_points: vec!["Douze colonnes".into()],
        decisions: vec![],
        actions: vec![ActionItem {
            what: "Tester la grille".into(),
            owner: None,
            due: None,
            t: Some(90.0),
        }],
        open_questions: vec![],
        sections: vec![SummarySection {
            t0: 30.0,
            t1: 600.0,
            title: "Grilles".into(),
            text: "Pourquoi une grille.".into(),
        }],
    };
    let d = digest_of_summary(&summary);
    assert_eq!(d.overview, "Vidéo sur les grilles.");
    assert_eq!(d.notes[0].text, "Grilles — Pourquoi une grille.");
    assert_eq!(d.notes[0].anchor, Some(Anchor::Time { t: 30.0 }));
    assert_eq!(d.notes[1].anchor, None);
    assert_eq!(d.notes[2].anchor, Some(Anchor::Time { t: 90.0 }));
}

#[test]
fn a_document_digest_cites_its_pages() {
    let passages: Vec<DocumentPassage> = (1..=4)
        .map(|p| {
            (
                Some(Anchor::Page { page: p }),
                format!("Texte de la page {p}. ").repeat(20),
            )
        })
        .collect();
    let llm = FakeLlm::with_answers([
        r#"{"summary":"Début.","notes":[{"text":"Idée A","passage":"P2"},{"text":"Idée B","passage":"zz"}]}"#,
        "pas du json",
        r#"{"summary":"Fin.","notes":[{"text":"Idée C","passage":"[P1]"}]}"#,
    ]);
    let opts = ProjectOptions {
        block_max_chars: 1_000,
        ..ProjectOptions::default()
    };
    let mut steps = Vec::new();
    let d = digest_document(
        &llm,
        "Guide",
        &passages,
        &opts,
        &mut |p| steps.push(p),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(steps.len(), 2, "two blocks of two pages");
    assert_eq!(d.overview, "Début. Fin.");
    let notes: Vec<_> = d
        .notes
        .iter()
        .map(|n| (n.text.as_str(), n.anchor.clone()))
        .collect();
    assert_eq!(
        notes,
        [
            ("Idée A", Some(Anchor::Page { page: 2 })),
            // An unknown passage falls back to the first one of the block.
            ("Idée B", Some(Anchor::Page { page: 1 })),
            ("Idée C", Some(Anchor::Page { page: 3 })),
        ]
    );
    assert!(
        llm.requests.lock().unwrap()[0].messages[1]
            .content
            .contains("[P2] p. 2")
    );
}

#[test]
fn themes_cite_the_notes_and_fall_back_when_invalid() {
    let digest = SourceDigest {
        overview: "o".into(),
        notes: vec![
            DigestNote {
                text: "Grille de 12".into(),
                anchor: Some(Anchor::Time { t: 10.0 }),
            },
            DigestNote {
                text: "Contraste".into(),
                anchor: Some(Anchor::Time { t: 70.0 }),
            },
        ],
    };
    let llm = FakeLlm::with_answers([r#"{"themes":[
        {"title":"Mise en page","points":[{"text":"Utiliser une grille","notes":["n1"]}]},
        {"title":"Couleurs","points":[{"text":"Soigner le contraste","notes":["n2","n9",2]}]},
        {"title":"mise en page","points":[{"text":"Aligner","notes":[]}]}]}"#]);
    let themes = source_themes(
        &llm,
        "s1",
        "Vidéo",
        &digest,
        &ProjectOptions::default(),
        &mut no_progress(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(themes.len(), 2, "same titles are merged");
    assert_eq!(themes[0].points.len(), 2);
    assert_eq!(
        themes[0].points[0].refs,
        vec![SourceRef {
            source_id: "s1".into(),
            anchor: Some(Anchor::Time { t: 10.0 })
        }]
    );
    assert_eq!(themes[0].points[1].refs[0].anchor, None);
    assert_eq!(themes[1].points[0].refs.len(), 1, "duplicates removed");

    let bad = FakeLlm::with_answers(["{}", "{}"]);
    let themes = source_themes(
        &bad,
        "s1",
        "Vidéo",
        &digest,
        &ProjectOptions::default(),
        &mut no_progress(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(themes.len(), 1);
    assert_eq!(themes[0].title, "Points clés");
    assert_eq!(themes[0].points.len(), 2);
}

#[test]
fn the_synthesis_moves_points_by_code_and_keeps_forgotten_themes() {
    let sources = [
        source(
            "a",
            "Vidéo A",
            &[
                ("Grilles", &[("12 colonnes", 10.0)]),
                ("Couleurs", &[("Contraste AA", 20.0)]),
            ],
        ),
        source(
            "b",
            "Vidéo B",
            &[("Mise en page", &[("12 colonnes", 5.0), ("Marges", 8.0)])],
        ),
        source(
            "c",
            "Doc C",
            &[("Typographie", &[("Deux polices max", 1.0)])],
        ),
    ];
    let llm = FakeLlm::with_answers([r#"{"overview":"Les sources parlent de mise en page.",
        "themes":[{"title":"Mise en page","summary":"Grilles et marges.","members":["T1","T3","T1"]},
                  {"title":"Couleurs","summary":"","members":["T2","T42"]}],
        "outline":[{"title":"Structurer","points":["Grille"]},{"title":"","points":[]}]}"#]);
    let s = synthesize(
        &llm,
        &sources,
        &ProjectOptions::default(),
        &mut no_progress(),
        &CancelToken::new(),
    )
    .unwrap();
    assert!(!s.fallback);
    assert_eq!(s.overview, "Les sources parlent de mise en page.");
    assert_eq!(s.source_ids, ["a", "b", "c"]);
    let titles: Vec<_> = s.themes.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["Mise en page", "Couleurs", "Typographie"]);
    // « 12 colonnes » said in both videos: one point, two citations.
    let layout = &s.themes[0];
    assert_eq!(layout.points.len(), 2);
    assert_eq!(layout.points[0].refs.len(), 2);
    assert_eq!(layout.points[0].refs[1].source_id, "b");
    assert_eq!(s.outline.len(), 1);
    let prompt = &llm.requests.lock().unwrap()[0].messages[1].content;
    assert!(
        prompt.contains("[T3] Mise en page (source : Vidéo B)"),
        "{prompt}"
    );
}

#[test]
fn many_themes_are_merged_by_groups_then_together() {
    let titles: Vec<String> = (0..30).map(|i| format!("Thème numéro {i}")).collect();
    let sources: Vec<SourceThemes> = titles
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let point = format!("Un point assez long pour occuper de la place {i}");
            source(
                &format!("s{i}"),
                &format!("Source {i}"),
                &[(t.as_str(), &[(point.as_str(), 1.0)])],
            )
        })
        .collect();
    let opts = ProjectOptions {
        reduce_max_chars: 1_200,
        ..ProjectOptions::default()
    };
    // Every group merge answers « everything in one theme »; the
    // synthesis call (its prompt asks for an outline) answers « Tout ».
    struct ByPrompt(std::sync::Mutex<Vec<LlmRequest>>);
    impl LlmClient for ByPrompt {
        fn model_id(&self) -> String {
            "by-prompt".into()
        }
        fn complete(&self, req: &LlmRequest) -> ta_core::Result<String> {
            self.0.lock().unwrap().push(req.clone());
            let all: Vec<String> = (1..=30).map(|i| format!("\"T{i}\"")).collect();
            Ok(if req.messages[0].content.contains("outline") {
                format!(
                    r#"{{"overview":"Tout.","themes":[{{"title":"Tout","summary":"","members":[{}]}}],"outline":[]}}"#,
                    all.join(",")
                )
            } else {
                format!(
                    r#"{{"themes":[{{"title":"Groupe","summary":"","members":[{}]}}]}}"#,
                    all.join(",")
                )
            })
        }
    }
    let llm = ByPrompt(Default::default());
    let mut merges = 0;
    let s = synthesize(
        &llm,
        &sources,
        &opts,
        &mut |p| {
            if matches!(p, ProjectProgress::Merge { .. }) {
                merges += 1
            }
        },
        &CancelToken::new(),
    )
    .unwrap();
    assert!(merges >= 2, "{merges}");
    let total: usize = s.themes.iter().map(|t| t.points.len()).sum();
    assert_eq!(total, 30, "no point lost");
    assert_eq!(s.themes[0].title, "Tout");
    assert!(
        !s.outline.is_empty(),
        "outline from the themes when missing"
    );
    assert_eq!(s.themes.len(), 1);
    for r in llm.0.lock().unwrap().iter() {
        assert!(r.messages[1].content.chars().count() <= 1_300);
    }
}

#[test]
fn an_invalid_synthesis_falls_back_and_cancel_stops() {
    let sources = [
        source("a", "A", &[("Grilles", &[("x", 1.0)])]),
        source("b", "B", &[("grilles", &[("y", 2.0)])]),
    ];
    let llm = FakeLlm::with_answers(["nope", "nope"]);
    let s = synthesize(
        &llm,
        &sources,
        &ProjectOptions::default(),
        &mut no_progress(),
        &CancelToken::new(),
    )
    .unwrap();
    assert!(s.fallback);
    assert_eq!(s.themes.len(), 1);
    assert_eq!(s.themes[0].points.len(), 2);

    let cancel = CancelToken::new();
    cancel.cancel();
    let r = synthesize(
        &FakeLlm::default(),
        &sources,
        &ProjectOptions::default(),
        &mut no_progress(),
        &cancel,
    );
    assert!(matches!(r, Err(Error::Cancelled)));
    let empty = synthesize(
        &FakeLlm::default(),
        &[],
        &ProjectOptions::default(),
        &mut no_progress(),
        &cancel,
    )
    .unwrap();
    assert!(empty.themes.is_empty());
}
