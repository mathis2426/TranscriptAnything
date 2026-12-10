use std::sync::Mutex;

use ta_core::testing::FakeLlm;

use super::*;

type Answer = Box<dyn Fn(&str, &str) -> String + Send + Sync>;

/// LLM answering by pass (read from the system prompt), recording the
/// requests.
struct ScriptLlm {
    answer: Answer,
    requests: Mutex<Vec<LlmRequest>>,
}

impl ScriptLlm {
    fn new(answer: impl Fn(&str, &str) -> String + Send + Sync + 'static) -> Self {
        Self {
            answer: Box::new(answer),
            requests: Mutex::default(),
        }
    }

    fn requests(&self) -> Vec<LlmRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl LlmClient for ScriptLlm {
    fn model_id(&self) -> String {
        "script".into()
    }
    fn complete(&self, req: &LlmRequest) -> Result<String> {
        self.requests.lock().unwrap().push(req.clone());
        Ok((self.answer)(
            &req.messages[0].content,
            &req.messages[1].content,
        ))
    }
}

fn pass(system: &str) -> &'static str {
    if system.starts_with("Tu reçois les notes") {
        "extract"
    } else if system.starts_with("Tu reçois les sujets") {
        "cluster"
    } else if system.starts_with("Tu écris un chapitre") {
        "chapter"
    } else if system.contains("Construis la carte") {
        "map"
    } else if system.contains("checklist") {
        "checklist"
    } else {
        "overview"
    }
}

fn no_progress() -> impl FnMut(ProjectProgress) {
    |_| {}
}

fn idea(text: &str, topic: &str, emphasis: u8, core: bool, t: f64) -> Idea {
    Idea {
        text: text.into(),
        topic: topic.into(),
        emphasis,
        core,
        example: String::new(),
        actions: vec![format!("Appliquer : {text}")],
        terms: vec![],
        anchors: vec![Anchor::Time { t }],
    }
}

fn source(id: &str, title: &str, ideas: Vec<Idea>) -> CourseSource {
    CourseSource {
        source_id: id.into(),
        title: title.into(),
        extract: SourceExtract {
            overview: format!("{title} explique le sujet. Puis le détaille."),
            ideas,
        },
        video: true,
        duration_s: Some(600.0),
    }
}

/// Two videos: errors are said by both and stressed; signifiers by one;
/// typography is a passing remark.
fn two_videos() -> Vec<CourseSource> {
    vec![
        source(
            "a",
            "Premium Apps",
            vec![
                idea(
                    "Les erreurs font la qualité perçue.",
                    "Gestion des erreurs",
                    3,
                    true,
                    187.0,
                ),
                idea(
                    "Prévoir l'état vide.",
                    "Gestion des erreurs",
                    2,
                    false,
                    388.0,
                ),
                idea("Deux polices au plus.", "Typographie", 1, false, 420.0),
            ],
        ),
        source(
            "b",
            "UI Concepts",
            vec![
                idea(
                    "Un message d'erreur dit quoi faire.",
                    "Gestion des erreurs",
                    3,
                    true,
                    30.0,
                ),
                idea(
                    "Un bouton doit avoir l'air cliquable.",
                    "Signifiants",
                    2,
                    true,
                    0.0,
                ),
                idea("Le survol montre l'action.", "Signifiants", 1, false, 370.0),
            ],
        ),
    ]
}

#[test]
fn ideas_are_labelled_with_anchors_and_repetition() {
    let digest = SourceDigest {
        overview: "Une vidéo.".into(),
        notes: vec![
            DigestNote {
                text: "Erreurs — Une panne bien gérée rassure.".into(),
                anchor: Some(Anchor::Time { t: 10.0 }),
            },
            DigestNote {
                text: "Erreurs — Exemple du jeu hors ligne.".into(),
                anchor: Some(Anchor::Time { t: 20.0 }),
            },
            DigestNote {
                text: "Erreurs — On y revient.".into(),
                anchor: Some(Anchor::Time { t: 30.0 }),
            },
        ],
    };
    let llm = FakeLlm::with_answers([json!({"ideas": [
        {"text": "Une panne bien gérée rassure.", "topic": "Gestion des erreurs", "emphasis": 2,
         "role": "core", "example": "Le jeu hors ligne.", "actions": ["Tester en coupant le réseau"],
         "terms": [{"term": "design theater", "definition": "une interface de vitrine"}],
         "notes": ["n1", "n2", "n3"]},
        {"text": "Une panne bien gérée rassure.", "topic": "doublon", "emphasis": 1, "role": "support",
         "example": "", "actions": [], "terms": [], "notes": []},
        {"text": "Anecdote.", "topic": "", "emphasis": "9", "role": "illustration",
         "example": "", "actions": [], "terms": [], "notes": [7]}
    ]})
    .to_string()]);
    let x = extract_source(
        &llm,
        "Vidéo",
        &digest,
        &ProjectOptions::default(),
        &mut no_progress(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(x.overview, "Une vidéo.");
    assert_eq!(x.ideas.len(), 2, "the duplicate is dropped");
    let first = &x.ideas[0];
    // Cited in three notes: emphasis raised from 2 to 3.
    assert_eq!((first.emphasis, first.core), (3, true));
    assert_eq!(first.anchors.len(), 3);
    assert_eq!(first.terms[0].term, "design theater");
    let second = &x.ideas[1];
    assert_eq!((second.topic.as_str(), second.emphasis), ("Points clés", 3));
    assert!(second.anchors.is_empty(), "unknown note number");
}

#[test]
fn an_invalid_extraction_falls_back_to_the_notes() {
    let digest = SourceDigest {
        overview: String::new(),
        notes: vec![
            DigestNote {
                text: "Grilles — Douze colonnes.".into(),
                anchor: Some(Anchor::Time { t: 5.0 }),
            },
            DigestNote {
                text: "À faire : Tester la grille".into(),
                anchor: None,
            },
        ],
    };
    let llm = FakeLlm::with_answers(["pas du JSON", "{}"]);
    let x = extract_source(
        &llm,
        "V",
        &digest,
        &ProjectOptions::default(),
        &mut no_progress(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(x.ideas.len(), 1);
    assert_eq!(x.ideas[0].topic, "Grilles");
    assert_eq!(x.ideas[0].text, "Douze colonnes.");
    assert_eq!(x.ideas[0].actions, ["Tester la grille"]);
    assert_eq!(llm.requests.lock().unwrap().len(), 2, "one retry");
}

#[test]
fn scores_follow_sources_emphasis_and_role() {
    let sources = two_videos();
    let clusters = topic_groups(&sources);
    let titles: Vec<&str> = clusters.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(
        titles,
        ["Gestion des erreurs", "Typographie", "Signifiants"]
    );
    let scores = score_clusters(&clusters, &sources);
    // Errors: both sources, stressed, core → the highest.
    assert_eq!(scores[0].sources, 1.0);
    assert!(scores[0].total > scores[2].total);
    assert!(scores[2].total > scores[1].total);
    assert_eq!(scores[1].sources, 0.5);
    assert_eq!(scores[1].emphasis, 0.0);
    let planned = plan_chapters(clusters, &sources);
    let order: Vec<(&str, Level)> = planned
        .iter()
        .map(|p| (p.cluster.title.as_str(), p.level))
        .collect();
    assert_eq!(
        order,
        [
            ("Gestion des erreurs", Level::Essential),
            ("Signifiants", Level::Important),
            ("Typographie", Level::Bonus),
        ]
    );
    assert_eq!(planned[0].id, "gestion des erreurs".replace(' ', "-"));
}

#[test]
fn levels_from_relative_scores() {
    use Level::*;
    assert_eq!(
        levels_of(&[1.0, 0.9, 0.7, 0.3], false),
        [Essential, Essential, Important, Bonus]
    );
    // Two chapters: only one essential.
    assert_eq!(levels_of(&[1.0, 0.95], false), [Essential, Important]);
    assert_eq!(
        levels_of(&[1.0, 0.7, 0.65, 0.64], true),
        [Essential, Important, Important, Bonus]
    );
    assert_eq!(levels_of(&[0.0], false), [Essential]);
}

#[test]
fn many_clusters_are_capped_and_the_rest_merged_as_bonus() {
    let ideas: Vec<Idea> = (0..6)
        .map(|i| {
            idea(
                &format!("Idée {i}"),
                &format!("Sujet {i}"),
                1,
                false,
                i as f64,
            )
        })
        .collect();
    let sources = vec![source("a", "A", ideas)];
    let planned = plan_chapters(topic_groups(&sources), &sources);
    assert_eq!(planned.len(), MAX_CHAPTERS);
    assert_eq!(planned[3].cluster.ideas.len(), 3);
    assert_eq!(planned[3].level, Level::Bonus);
    let ids: HashSet<&str> = planned.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids.len(), 4);
}

#[test]
fn similar_topics_merge_without_the_llm() {
    let sources = vec![
        source(
            "a",
            "A",
            vec![idea("x", "Gestion des erreurs", 1, false, 0.0)],
        ),
        source("b", "B", vec![idea("y", "Les erreurs", 1, false, 0.0)]),
        source("c", "C", vec![idea("z", "Couleurs", 1, false, 0.0)]),
    ];
    let merged = fallback_clusters(topic_groups(&sources));
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].ideas, [(0, 0), (1, 0)]);
}

fn happy_llm() -> ScriptLlm {
    ScriptLlm::new(|system, user| {
        match pass(system) {
            "cluster" => json!({"chapters": [
                {"title": "Soigner les erreurs", "members": ["T1"]},
                {"title": "Interface qui s'explique", "members": ["T2"]}
            ]}),
            "chapter" => {
                let title = if user.contains("erreur") { "Le soin des erreurs" } else { "Autre" };
                json!({"title": title, "takeaway": "Une app paraît premium par ses erreurs.",
                    "principle": "Un **signifiant** (un indice visuel) guide.", "example": "Le jeu hors ligne.",
                    "avoid": "Trois boutons identiques.", "prefer": "Un bouton plein.",
                    "actions": ["Prévoir 4 états", "Prévoir 4 états", "Écrire des messages utiles"],
                    "details": ["Étude de 2007."]})
            }
            "overview" => json!({"tldr": ["Un.", "**Deux**.", "Trois.", "Quatre."],
                "center": "Qualité perçue", "together": "Elles se complètent."}),
            "map" => json!({"notions": [
                {"chapter": "C1", "label": "Erreurs", "children": ["4 états", "Erreurs", "Messages"]},
                {"chapter": "C9", "label": "Hors sujet", "children": []}
            ]}),
            "checklist" => json!({"items": [
                {"text": "Une seule action principale.", "chapter": "C2"},
                {"text": "Chaque écran a ses 4 états.", "chapter": "C1"},
                {"text": "Chaque écran a ses 4 états.", "chapter": "C1"},
                {"text": "Deux polices.", "chapter": "C3"}
            ]}),
            _ => json!({}),
        }
        .to_string()
    })
}

#[test]
fn a_course_is_written_in_small_passes() {
    let sources = two_videos();
    let llm = happy_llm();
    let mut steps = Vec::new();
    let s = build_course(
        &llm,
        "UI UX design",
        &sources,
        &ProjectOptions::default(),
        &mut |p| steps.push(p),
        &CancelToken::new(),
    )
    .unwrap();
    assert!(!s.fallback);
    let course = s.course.unwrap();
    // Cluster: errors (T1) and signifiers (T2) grouped, typography (T3)
    // left alone by the LLM keeps its own chapter.
    let chapters: Vec<(&str, Level)> = course
        .chapters
        .iter()
        .map(|c| (c.title.as_str(), c.level))
        .collect();
    assert_eq!(
        chapters,
        [
            ("Le soin des erreurs", Level::Essential),
            ("Autre", Level::Important),
            ("Autre", Level::Bonus),
        ]
    );
    let first = &course.chapters[0];
    assert_eq!(first.source_ids, ["a", "b"], "« Dit par les 2 sources »");
    assert_eq!(
        first.actions,
        ["Prévoir 4 états", "Écrire des messages utiles"]
    );
    assert!(first.compare.is_some());
    // Chips: by source, then time; one per idea's main place.
    let chips: Vec<String> = first
        .refs
        .iter()
        .map(|r| format!("{}@{}", r.source_id, r.anchor.as_ref().unwrap().label()))
        .collect();
    assert_eq!(chips, ["a@3:07", "a@6:28", "b@0:30"]);
    assert_eq!(first.moments[0].anchor, Some(Anchor::Time { t: 187.0 }));
    // « Bon à savoir »: no callout nor comparison.
    let bonus = &course.chapters[2];
    assert!(bonus.takeaway.is_empty() && bonus.compare.is_none());
    assert_eq!(course.tldr.len(), 3);
    assert_eq!(course.map.center, "Qualité perçue");
    assert_eq!(course.map.notions[0].children, ["4 états", "Messages"]);
    assert!(course.map.notions[0].essential);
    // C2 and C3 had no valid notion: taken from their topics.
    assert_eq!(course.map.notions.len(), 3);
    assert_eq!(course.together, "Elles se complètent.");
    let checklist: Vec<(&str, bool)> = course
        .checklist
        .iter()
        .map(|i| (i.text.as_str(), i.essential))
        .collect();
    assert_eq!(
        checklist,
        [
            ("Chaque écran a ses 4 états.", true),
            ("Une seule action principale.", false),
            ("Deux polices.", false),
        ]
    );
    assert_eq!(course.sources[0].gist, "Premium Apps explique le sujet.");
    assert_eq!(s.overview, "Un. Deux. Trois.");
    assert_eq!(s.themes.len(), 3);
    // 1 cluster + 3 chapters + 3 final calls.
    assert_eq!(llm.requests().len(), 7);
    assert!(steps.contains(&ProjectProgress::Chapter { index: 2, count: 3 }));
    assert!(steps.contains(&ProjectProgress::Finish { index: 2, count: 3 }));
}

#[test]
fn essentials_get_most_of_the_space() {
    let sources = two_videos();
    let llm = happy_llm();
    build_course(
        &llm,
        "P",
        &sources,
        &ProjectOptions::default(),
        &mut no_progress(),
        &CancelToken::new(),
    )
    .unwrap();
    let chapters: Vec<LlmRequest> = llm
        .requests()
        .into_iter()
        .filter(|r| pass(&r.messages[0].content) == "chapter")
        .collect();
    let tokens: Vec<u32> = chapters.iter().map(|r| r.max_tokens).collect();
    assert_eq!(tokens, [900, 650, 400]);
    let essential = tokens[0] as f32 / tokens.iter().sum::<u32>() as f32;
    assert!(essential > 0.4, "the single essential takes {essential}");
    assert!(chapters[0].messages[0].content.contains("2 à 4 phrases"));
    assert!(
        chapters[2].messages[0]
            .content
            .contains("aucun (liste vide)")
    );
    // Writing rules for the model.
    assert!(
        chapters[0].messages[0]
            .content
            .contains("fusionne les sources")
    );
    assert!(
        chapters[0].messages[1]
            .content
            .contains("★ Les erreurs font")
    );
}

#[test]
fn every_pass_has_a_deterministic_fallback() {
    let sources = two_videos();
    let llm = FakeLlm::default(); // answers "{}": never valid
    let s = build_course(
        &llm,
        "UI UX design",
        &sources,
        &ProjectOptions::default(),
        &mut no_progress(),
        &CancelToken::new(),
    )
    .unwrap();
    assert!(s.fallback);
    let course = s.course.unwrap();
    assert_eq!(course.chapters.len(), 3);
    let first = &course.chapters[0];
    assert_eq!(first.title, "Gestion des erreurs");
    assert_eq!(first.level, Level::Essential);
    assert_eq!(first.takeaway, "Les erreurs font la qualité perçue.");
    assert!(!first.principle.is_empty());
    assert_eq!(course.tldr[0], first.takeaway);
    assert_eq!(course.map.center, "UI UX design");
    assert_eq!(course.map.notions.len(), 3);
    assert!(
        course
            .together
            .starts_with("Les 2 sources se rejoignent sur « Gestion des erreurs »")
    );
    assert!(course.checklist[0].essential);
    assert!(course.checklist.len() >= 3);
}

#[test]
fn cancelling_stops_the_course() {
    let cancel = CancelToken::new();
    cancel.cancel();
    let r = build_course(
        &FakeLlm::default(),
        "P",
        &two_videos(),
        &ProjectOptions::default(),
        &mut no_progress(),
        &cancel,
    );
    assert!(matches!(r, Err(Error::Cancelled)));
}

#[test]
fn themes_and_extracts_convert_both_ways() {
    let sources = two_videos();
    let themes = themes_of_extract("b", &sources[1].extract);
    assert_eq!(themes.len(), 2);
    assert_eq!(themes[1].points.len(), 2);
    assert_eq!(
        themes[1].points[0].refs[0].anchor,
        Some(Anchor::Time { t: 0.0 })
    );
    let back = extract_of_themes("o", &themes);
    assert_eq!(back.ideas.len(), 3);
    assert!(back.ideas[0].core && !back.ideas[2].core);
    assert_eq!(back.ideas[1].topic, "Signifiants");
}
