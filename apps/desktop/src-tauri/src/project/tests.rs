//! The project queue with a fake app (in-memory library, fake imports and
//! summaries, an LLM that answers by prompt): no network, no model.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ta_core::audio::Track;
use ta_core::llm::{LlmClient, LlmRequest};
use ta_core::project::Anchor;
use ta_core::transcript::{
    Provenance, Segment, SegmentState, SourceKind, SummarySection, Transcript, Word,
};
use ta_llm::project::{DOCUMENT_SYSTEM_PROMPT, THEMES_SYSTEM_PROMPT};

use super::*;

struct PromptLlm {
    calls: AtomicUsize,
}

impl LlmClient for PromptLlm {
    fn model_id(&self) -> String {
        "prompt".into()
    }
    fn complete(&self, req: &LlmRequest) -> ta_core::Result<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let system = &req.messages[0].content;
        Ok(if system.starts_with(DOCUMENT_SYSTEM_PROMPT) {
            r#"{"summary":"Un guide des couleurs.","notes":[{"text":"Le contraste doit atteindre 4,5:1","passage":"P1"}]}"#
        } else if system.starts_with(THEMES_SYSTEM_PROMPT) {
            r#"{"themes":[{"title":"Accessibilité","points":[{"text":"Soigner le contraste","notes":["n1"]}]}]}"#
        } else {
            r#"{"overview":"Le projet parle d'accessibilité.","themes":[{"title":"Accessibilité","summary":"Contraste.","members":["T1","T2","T3","T4"]}],"outline":[{"title":"Introduction","points":["Pourquoi"]}]}"#
        }
        .into())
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
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            store: Arc::new(Store::open_in_memory().unwrap()),
            llm: Arc::new(PromptLlm {
                calls: AtomicUsize::new(0),
            }),
            model: AtomicBool::new(true),
            imports: AtomicUsize::new(0),
            summaries: AtomicUsize::new(0),
            sessions: AtomicUsize::new(0),
        })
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

    let synthesis = detail.synthesis.unwrap();
    assert_eq!(synthesis.overview, "Le projet parle d'accessibilité.");
    assert_eq!(synthesis.themes.len(), 1);
    assert_eq!(synthesis.outline[0].title, "Introduction");
    let refs: Vec<(String, Option<Anchor>)> = synthesis.themes[0].points[0]
        .refs
        .iter()
        .map(|r| (r.source_id.clone(), r.anchor.clone()))
        .collect();
    assert!(refs.contains(&(detail.sources[0].id.clone(), Some(Anchor::Time { t: 42.0 }))));
    assert!(refs.contains(&(doc_source.id.clone(), Some(Anchor::Page { page: 3 }))));
    assert!(out.changes.lock().unwrap().iter().all(|c| c == &p.id));
    assert_eq!(m.status(), QueueStatus::default());

    // A new source: only it is processed, then the merge runs again.
    let llm_calls = fake.llm.calls.load(Ordering::SeqCst);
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
    // Themes of the new source + the synthesis.
    assert_eq!(fake.llm.calls.load(Ordering::SeqCst), llm_calls + 2);
    let detail = store.project(&p.id).unwrap().unwrap();
    assert_eq!(detail.synthesis.unwrap().source_ids.len(), 5);

    // Removing a source, then « Régénérer »: only the merge.
    assert!(m.remove(&detail.sources[1].id).unwrap());
    m.run_pending();
    assert_eq!(fake.llm.calls.load(Ordering::SeqCst), llm_calls + 3);
    m.regenerate(&p.id).unwrap();
    m.run_pending();
    assert_eq!(fake.llm.calls.load(Ordering::SeqCst), llm_calls + 4);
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
