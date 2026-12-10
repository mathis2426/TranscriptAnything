//! Summary jobs with a fake backend (scripted LLM, in-memory library) and
//! the choice of the summary model.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use ta_core::audio::Track;
use ta_core::lang::LanguageProfile;
use ta_core::llm::{LlmClient, LlmRequest};
use ta_core::placement::Placement;
use ta_core::transcript::{
    Provenance, Segment, SegmentState, SourceKind, Summary, Transcript, Word,
};
use ta_llm::runtime::RuntimeVariant;
use ta_llm::summary::REDUCE_SYSTEM_PROMPT;
use ta_models::ModelFile;

use super::*;
use crate::lab::ChosenModel;

const MAP: &str = r#"{"topics":["Budget"],"decisions":["On garde le fournisseur"],
    "actions":[{"what":"Envoyer le devis","owner":"Alice","due":"","at":"03:00"}],
    "open_questions":[],"partial_summary":"Discussion du budget."}"#;
const REDUCE: &str = r#"{"overview":"Une vidéo sur le budget.","key_points":["Budget"],
    "decisions":["On garde le fournisseur"],
    "actions":[{"what":"Envoyer le devis","owner":"Alice","due":""}],
    "open_questions":[]}"#;

/// Answers a block analysis or the merge, by the prompt; waits for
/// [`ScriptLlm::release`] first when gated; fails once aborted.
#[derive(Default)]
struct ScriptLlm {
    calls: AtomicUsize,
    gated: AtomicBool,
    gate: Mutex<bool>,
    opened: Condvar,
    aborted: AtomicBool,
    entered: AtomicBool,
}

impl ScriptLlm {
    fn gated() -> Self {
        let llm = Self::default();
        llm.gated.store(true, Ordering::SeqCst);
        llm
    }

    fn release(&self) {
        *self.gate.lock().unwrap() = true;
        self.opened.notify_all();
    }

    fn abort(&self) {
        self.aborted.store(true, Ordering::SeqCst);
        self.release();
    }
}

impl LlmClient for ScriptLlm {
    fn model_id(&self) -> String {
        "script".into()
    }

    fn complete(&self, req: &LlmRequest) -> ta_core::Result<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.entered.store(true, Ordering::SeqCst);
        if self.gated.load(Ordering::SeqCst) {
            let mut open = self.gate.lock().unwrap();
            while !*open {
                open = self.opened.wait(open).unwrap();
            }
        }
        if self.aborted.load(Ordering::SeqCst) {
            return Err(ta_core::Error::Inference("connection reset".into()));
        }
        let reduce = req.messages[0].content.starts_with(REDUCE_SYSTEM_PROMPT);
        Ok(if reduce { REDUCE } else { MAP }.into())
    }
}

struct FakeSession(Arc<ScriptLlm>);

impl SummarySession for FakeSession {
    fn client(&self) -> Arc<dyn LlmClient> {
        self.0.clone()
    }
    fn abort(&self) {
        self.0.abort();
    }
}

struct FakeBackend {
    transcripts: Mutex<Vec<Transcript>>,
    plan: Mutex<Result<(), Unavailable>>,
    llm: Arc<ScriptLlm>,
    saved: Mutex<Vec<(String, Summary)>>,
    plans: Mutex<Vec<LanguageProfile>>,
}

impl FakeBackend {
    fn new(transcript: Transcript, llm: ScriptLlm) -> Self {
        Self {
            transcripts: Mutex::new(vec![transcript]),
            plan: Mutex::new(Ok(())),
            llm: Arc::new(llm),
            saved: Mutex::default(),
            plans: Mutex::default(),
        }
    }
}

impl SummaryBackend for FakeBackend {
    fn load(&self, transcript_id: &str) -> Result<Transcript, String> {
        self.transcripts
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.id == transcript_id)
            .cloned()
            .ok_or_else(|| "Cette transcription n'est plus dans la bibliothèque.".into())
    }

    fn plan(&self, profile: &LanguageProfile) -> Result<SummaryModel, Unavailable> {
        self.plans.lock().unwrap().push(profile.clone());
        self.plan.lock().unwrap().clone().map(|()| SummaryModel {
            id: "qwen3.5-2b-q4_k_m".into(),
            name: "Qwen3.5 2B".into(),
            placement: "carte graphique".into(),
            launch: None,
        })
    }

    fn start(&self, _model: &SummaryModel) -> Result<Arc<dyn SummarySession>, String> {
        // A new engine: the previous one was stopped.
        self.llm.aborted.store(false, Ordering::SeqCst);
        Ok(Arc::new(FakeSession(Arc::clone(&self.llm))))
    }

    fn save(&self, transcript_id: &str, summary: &Summary) -> Result<(), String> {
        self.saved
            .lock()
            .unwrap()
            .push((transcript_id.into(), summary.clone()));
        Ok(())
    }
}

#[derive(Default)]
struct Recorder(Mutex<Vec<SummaryStatus>>);

impl SummaryOutput for Recorder {
    fn status(&self, status: &SummaryStatus) {
        self.0.lock().unwrap().push(status.clone());
    }
}

/// A video of `minutes` minutes, one sentence every 30 s.
fn video(minutes: usize, profile: LanguageProfile) -> Transcript {
    let segments = (0..minutes * 2)
        .map(|i| {
            let t0 = i as f64 * 30.0;
            Segment {
                id: i as u64,
                rev: 0,
                state: SegmentState::Final,
                track: Track::File,
                speaker: None,
                words: vec![
                    Word::new(format!("phrase{i}"), t0, t0 + 12.0),
                    Word::new("budget", t0 + 12.0, t0 + 25.0),
                ],
                stable_len: 2,
                edits: vec![],
            }
        })
        .collect();
    Transcript {
        id: "t-video".into(),
        title: "Une vidéo".into(),
        source: SourceKind::File {
            path: "C:\\reunions\\point.mp4".into(),
        },
        created_at: "2026-12-09T10:00:00Z".into(),
        duration: minutes as f64 * 60.0,
        profile,
        speakers: vec![],
        segments,
        chapters: vec![],
        summary: None,
        provenance: Some(Provenance::Asr {
            model: "parakeet-tdt-0.6b-v3".into(),
        }),
    }
}

fn manager(backend: Arc<FakeBackend>) -> (SummaryManager, Arc<Recorder>) {
    let out = Arc::new(Recorder::default());
    (SummaryManager::new(backend, out.clone()), out)
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_end(m: &SummaryManager) -> SummaryStatus {
    wait_until("the end of the job", || {
        m.status().phase != SummaryPhase::Running
    });
    m.status()
}

#[test]
fn a_one_hour_video_is_summarised_saved_and_reported() {
    let backend = Arc::new(FakeBackend::new(
        video(60, LanguageProfile::FrEnMixed),
        ScriptLlm::default(),
    ));
    let (m, out) = manager(backend.clone());
    let first = m.start("t-video", true).unwrap();
    assert_eq!(first.phase, SummaryPhase::Running);
    assert!(first.automatic);
    let end = wait_end(&m);
    assert_eq!(end.phase, SummaryPhase::Finished, "{:?}", end.error);
    let summary = end.summary.clone().unwrap();
    assert_eq!(summary.overview, "Une vidéo sur le budget.");
    // Six blocks of 10 minutes, each a timed section of the outline.
    assert_eq!(summary.sections.len(), 6);
    assert_eq!(summary.sections[1].t0, 630.0);
    assert_eq!(backend.llm.calls.load(Ordering::SeqCst), 7);
    assert_eq!(end.fraction, 1.0);
    assert_eq!(end.model.as_deref(), Some("Qwen3.5 2B"));

    // Saved in the library before the final status.
    let saved = backend.saved.lock().unwrap().clone();
    assert_eq!(saved, [("t-video".to_owned(), summary)]);

    // Progress: loading, six analyses, the merge, saving, finished.
    let steps: Vec<_> = out.0.lock().unwrap().iter().map(|s| s.step).collect();
    assert_eq!(steps.first(), Some(&Some(SummaryStep::LoadingModel)));
    assert!(steps.contains(&Some(SummaryStep::Analysing)));
    assert!(steps.contains(&Some(SummaryStep::Merging)));
    assert!(steps.contains(&Some(SummaryStep::Saving)));
    let totals: Vec<usize> = out.0.lock().unwrap().iter().map(|s| s.total).collect();
    assert_eq!(totals.iter().max(), Some(&7));
    // The fraction never goes back.
    let fractions: Vec<f32> = out.0.lock().unwrap().iter().map(|s| s.fraction).collect();
    assert!(fractions.windows(2).all(|w| w[0] <= w[1]), "{fractions:?}");
}

#[test]
fn the_summary_is_french_unless_the_profile_is_english() {
    let t = video(1, LanguageProfile::FrEnMixed);
    assert_eq!(summary_options(&t).language.as_deref(), Some("fr"));
    let t = video(1, LanguageProfile::English);
    assert_eq!(summary_options(&t).language.as_deref(), Some("en"));
    let t = video(1, LanguageProfile::Other { lang: None });
    assert_eq!(summary_options(&t).language, None);
    // Sized for an 8 k context.
    let o = summary_options(&t);
    assert!(o.chunk_max_chars <= 12_000 && o.chunk_max_s <= 720.0);
    assert!(o.reduce_max_chars <= 16_000);
}

#[test]
fn cancel_stops_the_engine_and_saves_nothing() {
    let backend = Arc::new(FakeBackend::new(
        video(30, LanguageProfile::French),
        ScriptLlm::gated(),
    ));
    let (m, _out) = manager(backend.clone());
    m.start("t-video", false).unwrap();
    wait_until("the first request", || {
        backend.llm.entered.load(Ordering::SeqCst)
    });
    let status = m.cancel();
    // The job may already have stopped when `cancel` reads the status.
    assert!(
        matches!(status.phase, SummaryPhase::Running | SummaryPhase::Cancelled),
        "{:?}",
        status.phase
    );
    let end = wait_end(&m);
    assert_eq!(end.phase, SummaryPhase::Cancelled);
    assert!(backend.llm.aborted.load(Ordering::SeqCst));
    assert_eq!(backend.llm.calls.load(Ordering::SeqCst), 1);
    assert!(backend.saved.lock().unwrap().is_empty());
    // A new summary can start afterwards.
    backend.llm.aborted.store(false, Ordering::SeqCst);
    m.start("t-video", false).unwrap();
    assert_eq!(wait_end(&m).phase, SummaryPhase::Finished);
}

#[test]
fn one_summary_at_a_time() {
    let backend = Arc::new(FakeBackend::new(
        video(5, LanguageProfile::French),
        ScriptLlm::gated(),
    ));
    let (m, _out) = manager(backend.clone());
    let a = m.start("t-video", false).unwrap();
    // The same transcript: joins the running job (auto start + click).
    let b = m.start("t-video", false).unwrap();
    assert_eq!(a.job_id, b.job_id);
    let err = m.start("t-other", false).unwrap_err();
    assert!(err.contains("déjà en cours"), "{err}");
    backend.llm.release();
    assert_eq!(wait_end(&m).phase, SummaryPhase::Finished);
}

#[test]
fn a_missing_model_fails_with_what_to_download() {
    let backend = FakeBackend::new(video(5, LanguageProfile::French), ScriptLlm::default());
    *backend.plan.lock().unwrap() = Err(missing_model());
    let backend = Arc::new(backend);
    let (m, _out) = manager(backend.clone());
    assert!(!m.availability().ready);
    // After an import: queued, not failed.
    assert!(!m.enqueue("t-video"));
    assert_eq!(m.status().phase, SummaryPhase::Idle);
    assert_eq!(m.status().queued, ["t-video"]);
    m.dequeue("t-video");
    // A click: fails with the list.
    m.start("t-video", false).unwrap();
    let end = wait_end(&m);
    assert_eq!(end.phase, SummaryPhase::Failed);
    assert_eq!(end.missing[0].id, "qwen3.5-2b-q4_k_m");
    assert_eq!(backend.llm.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn unknown_and_empty_transcripts_fail_in_french() {
    let backend = Arc::new(FakeBackend::new(
        video(0, LanguageProfile::French),
        ScriptLlm::default(),
    ));
    let (m, _out) = manager(backend.clone());
    m.start("nope", false).unwrap();
    let end = wait_end(&m);
    assert_eq!(end.phase, SummaryPhase::Failed);
    assert!(end.error.unwrap().contains("bibliothèque"));
    m.start("t-video", false).unwrap();
    let end = wait_end(&m);
    assert!(end.error.unwrap().contains("vide"));
    // Auto start after an import: at once when a model is installed.
    assert!(m.enqueue("t-video"));
    assert_eq!(wait_end(&m).phase, SummaryPhase::Failed);
}

fn missing_model() -> Unavailable {
    Unavailable {
        message: "Pour écrire le résumé…".into(),
        missing: vec![MissingModel {
            id: "qwen3.5-2b-q4_k_m".into(),
            name: "Qwen3.5 2B".into(),
            size_mb: Some(1400),
        }],
    }
}

#[test]
fn imports_queue_their_summaries_until_the_model_is_downloaded() {
    let backend = FakeBackend::new(video(5, LanguageProfile::French), ScriptLlm::default());
    let mut second = video(5, LanguageProfile::French);
    second.id = "t-second".into();
    backend.transcripts.lock().unwrap().push(second);
    *backend.plan.lock().unwrap() = Err(missing_model());
    let backend = Arc::new(backend);
    let (m, out) = manager(backend.clone());
    // Two imports while the model is missing: both wait, nothing fails.
    assert!(!m.enqueue("t-video"));
    assert!(!m.enqueue("t-second"));
    assert!(!m.enqueue("t-video"), "no duplicate");
    assert_eq!(m.status().queued, ["t-video", "t-second"]);
    assert_eq!(out.0.lock().unwrap().last().unwrap().queued.len(), 2);
    assert!(!m.start_next(), "still no model");

    // The download finished: the first starts, the second follows on its own.
    *backend.plan.lock().unwrap() = Ok(());
    assert!(m.start_next());
    wait_until("both summaries", || {
        backend.saved.lock().unwrap().len() == 2
    });
    let saved: Vec<String> = backend
        .saved
        .lock()
        .unwrap()
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    assert_eq!(saved, ["t-video", "t-second"]);
    wait_until("the end", || m.status().phase == SummaryPhase::Finished);
    assert!(m.status().queued.is_empty());
    assert!(out.0.lock().unwrap().iter().any(|s| s.automatic));
}

#[test]
fn an_import_during_a_summary_waits_its_turn() {
    let backend = FakeBackend::new(video(5, LanguageProfile::French), ScriptLlm::gated());
    let mut second = video(5, LanguageProfile::French);
    second.id = "t-second".into();
    backend.transcripts.lock().unwrap().push(second);
    let backend = Arc::new(backend);
    let (m, _out) = manager(backend.clone());
    m.start("t-video", false).unwrap();
    assert!(!m.enqueue("t-second"));
    assert!(m.enqueue("t-video"), "already running");
    assert_eq!(m.status().queued, ["t-second"]);
    backend.llm.release();
    wait_until("both summaries", || {
        backend.saved.lock().unwrap().len() == 2
    });
}

// --- Model choice --------------------------------------------------------

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("ta-desktop-summary-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The runtime entry with a plain executable instead of the release
/// archive, so a test can "install" it.
fn runtime() -> ModelEntry {
    let mut entry = crate::llm::runtime_entry_for(RuntimeVariant::LinuxX64, "b1", false);
    entry.source.files = vec![ModelFile {
        path: ta_llm::runtime::server_exe_name(),
        sha256: None,
        size_bytes: None,
    }];
    entry
}

fn install(root: &std::path::Path, entry: &ModelEntry) {
    let dir = root.join(&entry.id);
    std::fs::create_dir_all(&dir).unwrap();
    for f in &entry.source.files {
        std::fs::write(dir.join(&f.path), b"x").unwrap();
    }
}

fn chosen_balanced() -> ChosenConfiguration {
    let report: serde_json::Value =
        serde_json::from_str(include_str!("../../../src/fixtures/lab-report.json")).unwrap();
    let configuration = report["configurations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["tier"] == "balanced")
        .unwrap()
        .clone();
    let model = |role: &str, id: &str| ChosenModel {
        role: role.into(),
        model_id: id.into(),
        model_name: String::new(),
    };
    ChosenConfiguration {
        version: 1,
        tier: "balanced".into(),
        profile: LanguageProfile::FrEnMixed,
        chosen_at: 0,
        models: vec![
            model("cleaning", "qwen3.5-2b-q4_k_m"),
            model("summary", "qwen3.5-9b-q4_k_m"),
        ],
        configuration,
    }
}

#[test]
fn the_planned_summary_model_is_used_with_its_placement() {
    let root = tmp("planned");
    let catalog = crate::models::catalog().unwrap();
    let rt = runtime();
    install(&root, &rt);
    install(&root, catalog.get("qwen3.5-2b-q4_k_m").unwrap());
    install(&root, catalog.get("qwen3.5-9b-q4_k_m").unwrap());
    let chosen = chosen_balanced();
    let profile = LanguageProfile::FrEnMixed;

    let m = plan_model(Some(&root), catalog, Some(&rt), Some(&chosen), &profile).unwrap();
    assert_eq!(m.id, "qwen3.5-9b-q4_k_m");
    let launch = m.launch.unwrap();
    assert_eq!(
        launch.placement.placement,
        Placement::Hybrid { gpu_layers: 23 }
    );
    assert!(launch.server.ends_with(ta_llm::runtime::server_exe_name()));

    // Only the cleaning model on disk: it writes the summary, on the GPU
    // as planned for the dictation.
    std::fs::remove_dir_all(root.join("qwen3.5-9b-q4_k_m")).unwrap();
    let m = plan_model(Some(&root), catalog, Some(&rt), Some(&chosen), &profile).unwrap();
    assert_eq!(m.id, "qwen3.5-2b-q4_k_m");
    assert_eq!(m.launch.unwrap().placement.placement, Placement::Gpu);

    // No calibration: the default cleaning model, on the processor.
    let m = plan_model(Some(&root), catalog, Some(&rt), None, &profile).unwrap();
    assert_eq!(m.id, "qwen3.5-2b-q4_k_m");
    assert_eq!(m.launch.unwrap().placement.placement, Placement::Cpu);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_runtime_or_model_lists_what_to_download() {
    let root = tmp("missing");
    let catalog = crate::models::catalog().unwrap();
    let rt = runtime();
    let profile = LanguageProfile::French;

    // Nothing installed, no calibration: the runtime and Qwen3.5 2B.
    let u = plan_model(Some(&root), catalog, Some(&rt), None, &profile).unwrap_err();
    let ids: Vec<&str> = u.missing.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["llama-server", "qwen3.5-2b-q4_k_m"]);
    assert!(u.message.contains("« Modèles »"), "{}", u.message);
    assert!(u.message.contains("Qwen3.5 2B"), "{}", u.message);

    // A model but no runtime: only the runtime.
    install(&root, catalog.get("qwen3.5-4b-q4_k_m").unwrap());
    let u = plan_model(Some(&root), catalog, Some(&rt), None, &profile).unwrap_err();
    let ids: Vec<&str> = u.missing.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["llama-server"]);

    // With the runtime, any installed llama.cpp model of the catalog works.
    install(&root, &rt);
    let m = plan_model(Some(&root), catalog, Some(&rt), None, &profile).unwrap();
    assert_eq!(m.id, "qwen3.5-4b-q4_k_m");

    // A platform without llama.cpp: no download can help.
    let u = plan_model(Some(&root), catalog, None, None, &profile).unwrap_err();
    assert!(u.missing.is_empty());
    std::fs::remove_dir_all(root).unwrap();
}
