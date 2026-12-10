//! The project queue with a fake app (in-memory library, fake imports and
//! summaries, an LLM that answers by prompt, fake frames): no network, no
//! model.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ta_core::audio::Track;
use ta_core::llm::{LlmClient, LlmRequest};
use ta_core::project::{Anchor, FigureChoice, Level};
use ta_core::transcript::{
    Provenance, Segment, SegmentState, SourceKind, SummarySection, Transcript, Word,
};
use ta_llm::course::{
    CHAPTER_SYSTEM_PROMPT, CHECKLIST_SYSTEM_PROMPT, CLUSTER_SYSTEM_PROMPT, EXTRACT_SYSTEM_PROMPT,
    MAP_SYSTEM_PROMPT, OVERVIEW_SYSTEM_PROMPT,
};
use ta_llm::project::DOCUMENT_SYSTEM_PROMPT;

use super::*;

struct PromptLlm {
    calls: AtomicUsize,
    /// Passes answered, in order (`extract`, `chapter`…).
    passes: Mutex<Vec<&'static str>>,
}

impl PromptLlm {
    fn count(&self, pass: &str) -> usize {
        self.passes
            .lock()
            .unwrap()
            .iter()
            .filter(|p| **p == pass)
            .count()
    }
}

const ANSWERS: [(&str, &str, &str); 7] = [
    (
        DOCUMENT_SYSTEM_PROMPT,
        "document",
        r#"{"summary":"Un guide des couleurs.","notes":[{"text":"Le contraste doit atteindre 4,5:1","passage":"P1"}]}"#,
    ),
    (
        EXTRACT_SYSTEM_PROMPT,
        "extract",
        r#"{"ideas":[{"text":"Soigner le contraste des textes","topic":"Accessibilité","emphasis":3,"role":"core","example":"Un gris clair sur blanc est illisible.","actions":["Vérifier le contraste"],"terms":[{"term":"contraste","definition":"l'écart de luminosité"}],"notes":["n1"]}]}"#,
    ),
    (
        CLUSTER_SYSTEM_PROMPT,
        "cluster",
        r#"{"chapters":[{"title":"Accessibilité","members":["T1"]}]}"#,
    ),
    (
        CHAPTER_SYSTEM_PROMPT,
        "chapter",
        r#"{"title":"Le contraste d'abord","takeaway":"Un texte lisible passe avant le style.","principle":"Le **contraste** (l'écart de luminosité) rend le texte lisible.","example":"Un gris clair sur blanc.","avoid":"","prefer":"","actions":["Vérifier le contraste"],"details":["Seuil de 4,5:1."]}"#,
    ),
    (
        OVERVIEW_SYSTEM_PROMPT,
        "overview",
        r#"{"tldr":["Le projet parle d'accessibilité.","Le contraste compte.","Vérifiez-le."],"center":"Accessibilité","together":"Les sources se complètent."}"#,
    ),
    (
        MAP_SYSTEM_PROMPT,
        "map",
        r#"{"notions":[{"chapter":"C1","label":"Contraste","children":["4,5:1"]}]}"#,
    ),
    (
        CHECKLIST_SYSTEM_PROMPT,
        "checklist",
        r#"{"items":[{"text":"Vérifier le contraste de chaque texte.","chapter":"C1"},{"text":"Tester en plein soleil.","chapter":"C1"},{"text":"Garder deux couleurs de texte.","chapter":"C1"}]}"#,
    ),
];

impl LlmClient for PromptLlm {
    fn model_id(&self) -> String {
        "prompt".into()
    }
    fn complete(&self, req: &LlmRequest) -> ta_core::Result<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let system = &req.messages[0].content;
        let (_, pass, answer) = ANSWERS
            .iter()
            .find(|(prompt, _, _)| system.starts_with(prompt.lines().next().unwrap_or_default()))
            .copied()
            .unwrap_or(("", "other", "{}"));
        self.passes.lock().unwrap().push(pass);
        Ok(answer.into())
    }
}

struct Session(Arc<PromptLlm>);

impl SummarySession for Session {
    fn client(&self) -> Arc<dyn LlmClient> {
        Arc::clone(&self.0) as Arc<dyn LlmClient>
    }
    fn abort(&self) {}
}

struct Fake {
    store: Arc<Store>,
    llm: Arc<PromptLlm>,
    model: AtomicBool,
    imports: AtomicUsize,
    summaries: AtomicUsize,
    sessions: AtomicUsize,
    /// Catalog models installed for the project tiers.
    tiers: Mutex<Vec<&'static str>>,
    /// Models started through [`ProjectBackend::start_model`].
    started: Mutex<Vec<String>>,
    frames: PathBuf,
    /// Frames captured: (video, seconds).
    captures: Mutex<Vec<(FrameSource, f64)>>,
}

impl Fake {
    fn new() -> Arc<Self> {
        static N: AtomicUsize = AtomicUsize::new(0);
        let frames = std::env::temp_dir().join(format!(
            "ta-project-frames-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&frames);
        Arc::new(Self {
            store: Arc::new(Store::open_in_memory().unwrap()),
            llm: Arc::new(PromptLlm {
                calls: AtomicUsize::new(0),
                passes: Mutex::default(),
            }),
            model: AtomicBool::new(true),
            imports: AtomicUsize::new(0),
            summaries: AtomicUsize::new(0),
            sessions: AtomicUsize::new(0),
            tiers: Mutex::default(),
            started: Mutex::default(),
            frames,
            captures: Mutex::default(),
        })
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.frames);
    }
}

fn transcript(id: &str, title: &str) -> Transcript {
    Transcript {
        id: id.into(),
        title: title.into(),
        source: SourceKind::Url {
            url: "https://www.youtube.com/watch?v=abc".into(),
        },
        created_at: "2026-12-10T10:00:00Z".into(),
        duration: 120.0,
        profile: LanguageProfile::French,
        speakers: vec![],
        segments: vec![Segment {
            id: 0,
            rev: 0,
            state: SegmentState::Final,
            track: Track::File,
            speaker: None,
            words: vec![Word::new("contraste", 0.0, 1.0)],
            stable_len: 1,
            edits: vec![],
        }],
        chapters: vec![],
        summary: None,
        provenance: Some(Provenance::Asr { model: "m".into() }),
    }
}

impl ProjectBackend for Fake {
    fn store(&self) -> Result<Arc<Store>, String> {
        Ok(Arc::clone(&self.store))
    }

    fn import(
        &self,
        input: &SourceInput,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(Option<f32>),
    ) -> Result<String, String> {
        let n = self.imports.fetch_add(1, Ordering::SeqCst);
        let SourceInput::Youtube { url } = input else {
            return Err("fichier illisible".into());
        };
        if url.contains("slow") {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !cancel.is_cancelled() && Instant::now() < deadline {
                progress(Some(0.5));
                std::thread::sleep(Duration::from_millis(5));
            }
            return Err("Transcription annulée.".into());
        }
        let id = format!("tr-{n}");
        self.store
            .save(
                &transcript(&id, &format!("Vidéo {n}")),
                ta_store::Origin::Import,
            )
            .unwrap();
        progress(Some(1.0));
        Ok(id)
    }

    fn summary(
        &self,
        transcript_id: &str,
        _cancel: &CancelToken,
        _progress: &mut dyn FnMut(Option<f32>),
    ) -> Result<Summary, String> {
        self.summaries.fetch_add(1, Ordering::SeqCst);
        let summary = Summary {
            overview: "Une vidéo sur le contraste.".into(),
            sections: vec![SummarySection {
                t0: 42.0,
                t1: 120.0,
                title: "Contraste".into(),
                text: "Le contraste des couleurs.".into(),
            }],
            ..Summary::default()
        };
        self.store
            .set_summary(transcript_id, Some(&summary))
            .map_err(|e| e.to_string())?;
        Ok(summary)
    }

    fn llm_available(&self) -> Result<(), Unavailable> {
        if self.model.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(Unavailable {
                message: "Téléchargez « Qwen3.5 2B ».".into(),
                missing: vec![MissingModel {
                    id: "qwen3.5-2b-q4_k_m".into(),
                    name: "Qwen3.5 2B".into(),
                    size_mb: Some(1400),
                }],
            })
        }
    }

    fn start_llm(&self) -> Result<Arc<dyn SummarySession>, String> {
        self.sessions.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(Session(Arc::clone(&self.llm))))
    }

    fn read_document(&self, path: &str) -> Result<ta_docs::ExtractedDocument, String> {
        if path.ends_with("broken.pdf") {
            return Err("PDF illisible.".into());
        }
        Ok(ta_docs::ExtractedDocument {
            title: Some("Guide des couleurs".into()),
            kind: ta_docs::DocKind::Pdf,
            page_count: Some(3),
            chunks: vec![ta_docs::Chunk {
                anchor: Some(Anchor::Page { page: 3 }),
                text: "Le contraste doit atteindre 4,5:1.".into(),
            }],
        })
    }

    fn fetch_web(
        &self,
        _url: &str,
        _cancel: &CancelToken,
    ) -> Result<ta_docs::ExtractedDocument, String> {
        Ok(ta_docs::extract_html(
            "<title>Article</title><p>Un article assez long sur le contraste des interfaces web.</p>",
        ))
    }

    fn plan_model(&self, model_id: &str) -> Result<SummaryModel, Unavailable> {
        if self.tiers.lock().unwrap().contains(&model_id) {
            Ok(SummaryModel {
                id: model_id.into(),
                name: model_id.into(),
                placement: "carte graphique".into(),
                launch: None,
            })
        } else {
            Err(Unavailable {
                message: "absent".into(),
                missing: Vec::new(),
            })
        }
    }

    fn start_model(&self, model: &SummaryModel) -> Result<Arc<dyn SummarySession>, String> {
        self.started.lock().unwrap().push(model.id.clone());
        self.start_llm()
    }

    fn frames_dir(&self, project_id: &str) -> Option<PathBuf> {
        Some(self.frames.join(project_id))
    }

    fn capture_frame(
        &self,
        video: &FrameSource,
        t: f64,
        output: &Path,
        _cancel: &CancelToken,
    ) -> Result<(), String> {
        self.captures.lock().unwrap().push((video.clone(), t));
        std::fs::create_dir_all(output.parent().unwrap()).unwrap();
        std::fs::write(output, [0xFF, 0xD8, 0xFF]).map_err(|e| e.to_string())
    }
}

#[derive(Default)]
struct Recorder {
    changes: Mutex<Vec<String>>,
    queue: Mutex<Vec<QueueStatus>>,
}

impl ProjectOutput for Recorder {
    fn changed(&self, project_id: &str) {
        self.changes.lock().unwrap().push(project_id.into());
    }
    fn queue(&self, status: &QueueStatus) {
        self.queue.lock().unwrap().push(status.clone());
    }
}

fn manager(fake: &Arc<Fake>) -> (ProjectManager, Arc<Recorder>) {
    let out = Arc::new(Recorder::default());
    let m = ProjectManager::new(
        Arc::clone(fake) as Arc<dyn ProjectBackend>,
        out.clone(),
        ProjectOptions::default(),
    );
    (m, out)
}

fn statuses(fake: &Fake, project: &str) -> Vec<SourceStatus> {
    fake.store
        .project(project)
        .unwrap()
        .unwrap()
        .sources
        .iter()
        .map(|s| s.status)
        .collect()
}

#[test]
fn links_and_files_are_classified() {
    assert!(matches!(
        classify_link("https://youtu.be/dQw4w9WgXcQ"),
        Ok(SourceInput::Youtube { .. })
    ));
    assert!(matches!(
        classify_link("https://example.org/article"),
        Ok(SourceInput::Web { .. })
    ));
    assert!(classify_link("bonjour").is_err());
    assert!(matches!(
        classify_path("/a/cours.MP4"),
        Ok(SourceInput::Media { .. })
    ));
    assert!(matches!(
        classify_path("C:\\a\\guide.pdf"),
        Ok(SourceInput::Document { .. })
    ));
    assert!(matches!(
        classify_path("/a/notes.md"),
        Ok(SourceInput::Document { .. })
    ));
    assert!(classify_path("/a/tableur.xlsx").is_err());
}

#[test]
fn a_project_digests_videos_documents_and_pages_into_themes() {
    let fake = Fake::new();
    let (m, out) = manager(&fake);
    let store = Arc::clone(&fake.store);
    store
        .save(&transcript("tr-lib", "Déjà là"), ta_store::Origin::Import)
        .unwrap();
    let p = store.create_project("UI design").unwrap();
    let added = m
        .add(
            &p.id,
            &AddRequest {
                text: Some(
                    "https://youtu.be/dQw4w9WgXcQ\n\n  https://example.org/a  \npas un lien\nhttps://youtu.be/dQw4w9WgXcQ"
                        .into(),
                ),
                paths: vec!["/docs/guide.pdf".into(), "/x/feuille.xlsx".into()],
                transcripts: vec!["tr-lib".into()],
            },
        )
        .unwrap();
    assert_eq!(added.added.len(), 4);
    let reasons: Vec<&str> = added.rejected.iter().map(|r| r.input.as_str()).collect();
    assert_eq!(
        reasons,
        [
            "pas un lien",
            "feuille.xlsx",
            "https://youtu.be/dQw4w9WgXcQ"
        ]
    );
    assert!(added.rejected[2].reason.contains("déjà"));

    m.run_pending();
    assert_eq!(statuses(&fake, &p.id), [SourceStatus::Ready; 4]);
    assert_eq!(fake.imports.load(Ordering::SeqCst), 1);
    assert_eq!(
        fake.summaries.load(Ordering::SeqCst),
        2,
        "video + library item"
    );
    let detail = store.project(&p.id).unwrap().unwrap();
    assert!(!detail.stale);
    let titles: Vec<&str> = detail.sources.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(
        titles,
        ["Vidéo 0", "Article", "Guide des couleurs", "Déjà là"]
    );
    let doc_source = &detail.sources[2];
    let doc = store
        .document(doc_source.document_id.as_ref().unwrap())
        .unwrap()
        .unwrap();
    assert!(doc.digest.is_some(), "document digest cached");

    // Every source was read once: its ideas are cached.
    assert_eq!(fake.llm.count("extract"), 4);
    assert_eq!(fake.llm.count("document"), 2, "PDF + web page");
    for s in &detail.sources {
        assert!(
            store.source_extract(&s.id).unwrap().is_some(),
            "{}",
            s.title
        );
        assert!(s.has_themes, "« Par source » of {}", s.title);
    }

    // The course sheet: one chapter cited by the 4 sources.
    let synthesis = detail.synthesis.unwrap();
    assert!(!synthesis.fallback, "{:?}", fake.llm.passes.lock().unwrap());
    let course = synthesis.course.as_ref().unwrap();
    assert_eq!(course.tldr.len(), 3);
    assert_eq!(course.chapters.len(), 1);
    let chapter = &course.chapters[0];
    assert_eq!(chapter.title, "Le contraste d'abord");
    assert_eq!(chapter.level, Level::Essential);
    assert_eq!(chapter.source_ids.len(), 4, "« Dit par les 4 sources »");
    let refs: Vec<(String, Option<Anchor>)> = chapter
        .refs
        .iter()
        .map(|r| (r.source_id.clone(), r.anchor.clone()))
        .collect();
    assert!(refs.contains(&(detail.sources[0].id.clone(), Some(Anchor::Time { t: 42.0 }))));
    assert!(refs.contains(&(doc_source.id.clone(), Some(Anchor::Page { page: 3 }))));
    // The legacy fields stay filled for older readers.
    assert!(
        synthesis
            .overview
            .starts_with("Le projet parle d'accessibilité.")
    );
    assert_eq!(synthesis.themes.len(), 1);
    // A frame of a cited moment of a video (the YouTube import first).
    let figure = chapter.figure.as_ref().expect("frame of the chapter");
    assert_eq!(figure.t, 42.0);
    assert!(fake.frames.join(&p.id).join(&figure.file).is_file());
    assert!(matches!(
        fake.captures.lock().unwrap()[0],
        (FrameSource::Youtube { .. }, 42.0)
    ));
    assert!(
        m.frame_data(&p.id, &figure.file)
            .unwrap()
            .unwrap()
            .starts_with("data:image/jpeg;base64,/9j/")
    );
    assert!(m.frame_data(&p.id, "../secret.jpg").is_err());
    // Each pass was shown.
    let details: Vec<String> = out
        .queue
        .lock()
        .unwrap()
        .iter()
        .filter_map(|q| q.detail.clone())
        .collect();
    assert!(
        details.contains(&"Chapitre 1 sur 1…".to_owned()),
        "{details:?}"
    );
    assert!(out.changes.lock().unwrap().iter().all(|c| c == &p.id));
    assert_eq!(m.status(), QueueStatus::default());

    // « Par source »: the summary and the ideas of each source.
    let notes = m.source_notes(&p.id).unwrap();
    assert_eq!(notes.len(), 4);
    assert_eq!(notes[0].overview, "Une vidéo sur le contraste.");
    assert_eq!(notes[0].themes[0].title, "Accessibilité");

    // A new source: only it is read, then the sheet is written again
    // from the cached ideas.
    let extracts = fake.llm.count("extract");
    let chapters = fake.llm.count("chapter");
    m.add(
        &p.id,
        &AddRequest {
            text: Some("https://youtu.be/aaaaaaaaaaa".into()),
            ..AddRequest::default()
        },
    )
    .unwrap();
    assert!(store.project(&p.id).unwrap().unwrap().stale);
    m.run_pending();
    assert_eq!(fake.imports.load(Ordering::SeqCst), 2);
    assert_eq!(fake.llm.count("extract"), extracts + 1);
    assert_eq!(fake.llm.count("document"), 2, "PDF + web page");
    assert_eq!(fake.llm.count("chapter"), chapters + 1);
    let detail = store.project(&p.id).unwrap().unwrap();
    assert_eq!(detail.synthesis.unwrap().source_ids.len(), 5);

    // Removing a source, then « Régénérer »: no source is read again.
    assert!(m.remove(&detail.sources[1].id).unwrap());
    m.run_pending();
    m.regenerate(&p.id).unwrap();
    m.run_pending();
    assert_eq!(fake.llm.count("extract"), extracts + 1);
    assert_eq!(fake.llm.count("chapter"), chapters + 3);
    assert_eq!(
        store
            .project(&p.id)
            .unwrap()
            .unwrap()
            .synthesis
            .unwrap()
            .source_ids
            .len(),
        4
    );
}

#[test]
fn without_a_model_sources_wait_then_resume_after_the_download() {
    let fake = Fake::new();
    fake.model.store(false, Ordering::SeqCst);
    let (m, _out) = manager(&fake);
    let p = fake.store.create_project("P").unwrap();
    m.add(
        &p.id,
        &AddRequest {
            text: Some("https://youtu.be/dQw4w9WgXcQ".into()),
            ..AddRequest::default()
        },
    )
    .unwrap();
    m.run_pending();
    // Transcribed (no model needed), then waiting for the model.
    assert_eq!(statuses(&fake, &p.id), [SourceStatus::Queued]);
    let source = &fake.store.project(&p.id).unwrap().unwrap().sources[0];
    assert_eq!(source.transcript_id.as_deref(), Some("tr-0"));
    let status = m.status();
    assert!(status.waiting_for_model);
    assert_eq!(status.missing[0].name, "Qwen3.5 2B");

    // The model is downloaded: the queue resumes, without importing again.
    fake.model.store(true, Ordering::SeqCst);
    m.wake();
    m.run_pending();
    assert_eq!(statuses(&fake, &p.id), [SourceStatus::Ready]);
    assert_eq!(fake.imports.load(Ordering::SeqCst), 1);
    assert!(!m.status().waiting_for_model);
    assert!(
        fake.store
            .project(&p.id)
            .unwrap()
            .unwrap()
            .synthesis
            .is_some()
    );
}

#[test]
fn failures_are_shown_and_can_be_retried() {
    let fake = Fake::new();
    let (m, _out) = manager(&fake);
    let p = fake.store.create_project("P").unwrap();
    let added = m
        .add(
            &p.id,
            &AddRequest {
                paths: vec!["/docs/broken.pdf".into()],
                ..AddRequest::default()
            },
        )
        .unwrap();
    m.run_pending();
    let source = fake
        .store
        .project_source(&added.added[0].id)
        .unwrap()
        .unwrap();
    assert_eq!(source.status, SourceStatus::Error);
    assert_eq!(source.error.as_deref(), Some("PDF illisible."));
    // No ready source: no synthesis, no LLM call.
    assert!(
        fake.store
            .project(&p.id)
            .unwrap()
            .unwrap()
            .synthesis
            .is_none()
    );
    assert_eq!(fake.sessions.load(Ordering::SeqCst), 0);
    let retried = m.retry(&source.id).unwrap();
    assert_eq!(retried.status, SourceStatus::Queued);
    assert_eq!(retried.error, None);
}

#[test]
fn cancel_stops_the_current_source() {
    let fake = Fake::new();
    let (m, out) = manager(&fake);
    let p = fake.store.create_project("P").unwrap();
    m.add(
        &p.id,
        &AddRequest {
            text: Some("https://youtu.be/slowslowslo".into()),
            ..AddRequest::default()
        },
    )
    .unwrap();
    let worker = m.clone();
    let handle = std::thread::spawn(move || worker.run_pending());
    let deadline = Instant::now() + Duration::from_secs(10);
    while m.status().step != Some(QueueStep::Importing) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    m.cancel();
    handle.join().unwrap();
    let source = &fake.store.project(&p.id).unwrap().unwrap().sources[0];
    assert_eq!(source.status, SourceStatus::Error);
    assert!(source.error.as_deref().unwrap().contains("Réessayer"));
    assert!(
        out.queue
            .lock()
            .unwrap()
            .iter()
            .any(|q| q.fraction == Some(0.5))
    );
}

/// A project with one video, read and written.
fn one_video(fake: &Arc<Fake>, m: &ProjectManager) -> String {
    let p = fake.store.create_project("P").unwrap();
    m.add(
        &p.id,
        &AddRequest {
            text: Some("https://youtu.be/dQw4w9WgXcQ".into()),
            ..AddRequest::default()
        },
    )
    .unwrap();
    m.run_pending();
    p.id
}

#[test]
fn the_project_model_is_the_chosen_tier_when_installed() {
    let fake = Fake::new();
    *fake.tiers.lock().unwrap() = vec!["qwen3.5-2b-q4_k_m", "qwen3.5-4b-q4_k_m"];
    let (m, _out) = manager(&fake);
    let id = one_video(&fake, &m);
    // No choice: « Équilibré » (4B), for the extraction and the sheet.
    assert!(
        fake.started
            .lock()
            .unwrap()
            .iter()
            .all(|s| s == "qwen3.5-4b-q4_k_m")
    );
    let models = m.models(&id).unwrap();
    let rows: Vec<(&str, bool, bool)> = models
        .iter()
        .map(|c| (c.tier.as_str(), c.installed, c.selected))
        .collect();
    assert_eq!(
        rows,
        [
            ("fast", true, false),
            ("balanced", true, true),
            ("quality", false, false)
        ]
    );
    assert!(models[1].minutes.is_some() && models[2].minutes.is_none());
    assert!(models[0].name.starts_with("Qwen3.5 2B"));

    // « Rapide », then « Régénérer »: the 2B writes the sheet.
    m.set_model(&id, Some("fast")).unwrap();
    m.regenerate(&id).unwrap();
    m.run_pending();
    assert_eq!(
        fake.started.lock().unwrap().last().unwrap(),
        "qwen3.5-2b-q4_k_m"
    );
    // « Qualité » is not installed: the best installed one instead.
    m.set_model(&id, Some("quality")).unwrap();
    m.regenerate(&id).unwrap();
    m.run_pending();
    assert_eq!(
        fake.started.lock().unwrap().last().unwrap(),
        "qwen3.5-4b-q4_k_m"
    );
    assert!(m.set_model(&id, Some("huge")).is_err());
}

#[test]
fn levels_checklist_and_images_are_kept_across_regenerations() {
    let fake = Fake::new();
    let (m, out) = manager(&fake);
    let id = one_video(&fake, &m);
    let detail = fake.store.project(&id).unwrap().unwrap();
    let course = detail.synthesis.unwrap().course.unwrap();
    let chapter = course.chapters[0].id.clone();
    let item = course.checklist[0].id.clone();
    assert_eq!(course.chapters[0].level, Level::Essential);
    let llm_calls = fake.llm.calls.load(Ordering::SeqCst);

    // One click: shown at once, nothing is generated again.
    let changes = out.changes.lock().unwrap().len();
    let prefs = m.set_level(&id, &chapter, Some(Level::Bonus)).unwrap();
    assert_eq!(prefs.levels[&chapter], Level::Bonus);
    assert_eq!(out.changes.lock().unwrap().len(), changes + 1);
    m.set_checked(&id, &item, true).unwrap();
    m.remove_figure(&id, &chapter).unwrap();
    m.run_pending();
    assert_eq!(fake.llm.calls.load(Ordering::SeqCst), llm_calls);
    let detail = fake.store.project(&id).unwrap().unwrap();
    assert!(!detail.stale);
    let course = detail.synthesis.as_ref().unwrap().course.as_ref().unwrap();
    assert_eq!(course.ordered(&detail.prefs)[0].0, Level::Bonus);
    assert!(
        course
            .figure_of(&course.chapters[0], &detail.prefs)
            .is_none()
    );

    // « Régénérer » keeps the user's choices.
    m.regenerate(&id).unwrap();
    m.run_pending();
    let detail = fake.store.project(&id).unwrap().unwrap();
    assert_eq!(detail.prefs.levels[&chapter], Level::Bonus);
    assert_eq!(detail.prefs.checked, std::slice::from_ref(&item));
    assert_eq!(detail.prefs.figures[&chapter], FigureChoice::Removed);

    // « changer » brings an image back; back to the generated level.
    let prefs = m.change_figure(&id, &chapter).unwrap();
    assert!(matches!(&prefs.figures[&chapter], FigureChoice::At(f) if f.t == 42.0));
    let prefs = m.set_level(&id, &chapter, None).unwrap();
    assert!(prefs.levels.is_empty());
    let prefs = m.set_checked(&id, &item, false).unwrap();
    assert!(prefs.checked.is_empty());
    assert!(m.set_level("nope", &chapter, None).is_err());

    // Markdown: the sheet and its image next to it.
    let dir = fake.frames.join("export");
    std::fs::create_dir_all(&dir).unwrap();
    let md = dir.join("Fiche.md");
    course::write_markdown(&m, &id, &md).unwrap();
    let text = std::fs::read_to_string(&md).unwrap();
    assert!(text.contains("**En 30 secondes**"), "{text}");
    assert!(text.contains("](Fiche_images/"), "{text}");
    assert!(std::fs::read_dir(dir.join("Fiche_images")).unwrap().count() == 1);
}
