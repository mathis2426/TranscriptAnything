//! Live session tests: fake engines and sources for the state machine
//! (start/stop, shortcut, pending start, erase → Backspace, Escape, warnings,
//! microphone fallback, cleaning with a scripted LLM and the correction
//! modes), and an end-to-end run on real models (ignored unless
//! `TA_MODELS_DIR` holds them).

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ta_core::audio::{AudioChunk, AudioSource, ChunkSink, SourceInfo, Track};
use ta_core::job::{JobEvent, JobWarning};
use ta_core::lang::LanguageProfile;
use ta_core::llm::LlmClient;
use ta_core::testing::EnergyVad;
use ta_core::vad::Vad;
use ta_dictate::{
    DictationEvent, InjectionAction, InjectionMachine, InjectionPolicy, Injector, KeyState,
    MachineConfig, RecordingInjector, ShortcutMode, ShortcutTracker,
};
use ta_pipeline::TranscriptView;
use ta_pipeline::sim::{Scenario, SimSelfRepairLlm};

use super::manager::{EngineStatus, SessionStatus};
use super::session::dictation_events;
use super::settings::{AudioLevel, CorrectionMode};
use super::*;
use crate::engines::{EngineLoader, LiveModels, LoadProgress, LoadedEngines, VadFactory};
use crate::llm::{CleaningEngine, CleaningStatus};

// ------------------------------------------------------------------ fakes

#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<JobEvent>>,
    previews: Mutex<Vec<Option<String>>>,
    injections: Mutex<Vec<InjectionReport>>,
    statuses: Mutex<Vec<LiveStatus>>,
    levels: Mutex<Vec<AudioLevel>>,
    finished: Mutex<Vec<SessionRecord>>,
}

impl LiveOutput for Recorder {
    fn job_event(&self, event: &JobEvent) {
        self.events.lock().unwrap().push(event.clone());
    }
    fn preview(&self, text: Option<String>) {
        self.previews.lock().unwrap().push(text);
    }
    fn injection(&self, report: &InjectionReport) {
        self.injections.lock().unwrap().push(report.clone());
    }
    fn level(&self, level: &AudioLevel) {
        self.levels.lock().unwrap().push(*level);
    }

    fn session_finished(&self, record: &SessionRecord) {
        self.finished.lock().unwrap().push(record.clone());
    }
}

impl StatusOutput for Recorder {
    fn status(&self, status: &LiveStatus) {
        self.statuses.lock().unwrap().push(status.clone());
    }
}

/// Injection machine + fake text field.
struct FieldSink {
    state: Mutex<(InjectionMachine, RecordingInjector)>,
}

impl FieldSink {
    fn new(policy: InjectionPolicy) -> Self {
        let config = MachineConfig {
            policy,
            ..MachineConfig::default()
        };
        Self {
            state: Mutex::new((InjectionMachine::new(config), RecordingInjector::default())),
        }
    }
    fn text(&self) -> String {
        self.state.lock().unwrap().1.text.clone()
    }
    fn actions(&self) -> Vec<InjectionAction> {
        self.state.lock().unwrap().1.actions.clone()
    }
}

impl InjectionSink for FieldSink {
    fn machine_config(&self) -> MachineConfig {
        *self.state.lock().unwrap().0.config()
    }
    fn run(&self, events: Vec<DictationEvent>) -> Result<Vec<InjectionAction>, String> {
        let mut st = self.state.lock().unwrap();
        let actions = st.0.handle_all(events);
        st.1.apply(&actions).map_err(|e| e.to_string())?;
        Ok(actions)
    }
}

/// Loader of scripted engines; optionally blocked until `gate` receives.
struct SimLoader {
    scenario: Scenario,
    gate: Option<Mutex<Receiver<()>>>,
    fail: Option<String>,
    loads: Mutex<u32>,
    /// Models the loader would load now (`EngineLoader::plan`).
    plan: Mutex<Option<LiveModels>>,
    /// Scripted cleaning LLM (`None`: rules only).
    llm: Option<Arc<dyn LlmClient>>,
}

impl SimLoader {
    fn new(scenario: Scenario) -> Self {
        Self {
            scenario,
            gate: None,
            fail: None,
            loads: Mutex::new(0),
            plan: Mutex::new(None),
            llm: None,
        }
    }

    fn with_llm(mut self, llm: Arc<dyn LlmClient>) -> Self {
        self.llm = Some(llm);
        self
    }
}

impl EngineLoader for SimLoader {
    fn plan(&self, _profile: &LanguageProfile) -> Option<LiveModels> {
        self.plan.lock().unwrap().clone()
    }

    fn load(
        &self,
        _profile: &LanguageProfile,
        progress: &dyn Fn(LoadProgress),
    ) -> Result<LoadedEngines, String> {
        *self.loads.lock().unwrap() += 1;
        progress(LoadProgress {
            step: 1,
            total: 3,
            name: "sim".into(),
        });
        if let Some(gate) = &self.gate {
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(10));
        }
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        let vad: VadFactory =
            Arc::new(|config| Ok(Box::new(EnergyVad::new(config)) as Box<dyn Vad>));
        let engines = LoadedEngines::new(
            self.plan.lock().unwrap().clone(),
            Box::new(self.scenario.streaming_asr()),
            Arc::new(self.scenario.batch_asr()),
            vad,
        );
        Ok(match &self.llm {
            Some(llm) => engines.with_cleaning(CleaningEngine::with_client(
                Arc::clone(llm),
                CleaningStatus::Llm {
                    model: "sim".into(),
                    placement: "processeur".into(),
                },
            )),
            None => engines,
        })
    }
}

/// Pushes its chunks as fast as possible from its own thread.
struct ChunkSource {
    chunks: Option<Vec<AudioChunk>>,
    thread: Option<JoinHandle<()>>,
}

impl AudioSource for ChunkSource {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "test".into(),
            name: "test".into(),
            track: Track::Mic,
        }
    }
    fn start(&mut self, mut sink: ChunkSink) -> ta_core::Result<()> {
        let chunks = self.chunks.take().unwrap_or_default();
        self.thread = Some(std::thread::spawn(move || {
            for c in chunks {
                sink(c);
            }
        }));
        Ok(())
    }
    fn stop(&mut self) -> ta_core::Result<()> {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        Ok(())
    }
}

/// One queued chunk list per session; `Err` when the queue is empty. The
/// default device and [`USB_MIC`] exist, any other chosen device is gone.
#[derive(Default)]
struct Sources(Mutex<VecDeque<Vec<AudioChunk>>>);

const USB_MIC: &str = "wasapi:usb-mic";

impl SourceFactory for Sources {
    fn open(&self, mic: Option<&MicChoice>) -> Result<OpenedSource, String> {
        let (source, notice) = settings::open_with_fallback(mic, |selector| {
            if let ta_audio::DeviceSelector::Id(id) = selector
                && id != USB_MIC
            {
                return Err("device not found");
            }
            let chunks = self.0.lock().unwrap().pop_front().ok_or("test")?;
            Ok(ChunkSource {
                chunks: Some(chunks),
                thread: None,
            })
        })?;
        Ok((Box::new(source), notice))
    }
}

struct Harness {
    manager: LiveManager,
    out: Arc<Recorder>,
    field: Arc<FieldSink>,
    sources: Arc<Sources>,
}

fn harness(loader: SimLoader, policy: InjectionPolicy) -> Harness {
    let out = Arc::new(Recorder::default());
    let field = Arc::new(FieldSink::new(policy));
    let sources = Arc::new(Sources::default());
    let manager = LiveManager::new(LiveDeps {
        loader: Arc::new(loader),
        sources: sources.clone(),
        output: out.clone(),
        status: out.clone(),
        injection: Some(field.clone()),
    });
    Harness {
        manager,
        out,
        field,
        sources,
    }
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < deadline, "timeout waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl Harness {
    fn wait_listening(&self) {
        wait_for("listening", || {
            matches!(
                self.manager.status().session,
                SessionStatus::Listening { .. }
            )
        });
    }
    fn wait_idle(&self) {
        wait_for("idle session", || {
            self.manager.status().session == SessionStatus::Idle
        });
    }
    fn wait_ready(&self) {
        wait_for("engines ready", || {
            matches!(self.manager.status().engines, EngineStatus::Ready { .. })
        });
    }
    /// Runs one session with `chunks`: start, let the source push, stop.
    fn session(&self, chunks: Vec<AudioChunk>, inject: bool) {
        self.sources.0.lock().unwrap().push_back(chunks);
        self.manager.start(inject);
        self.wait_listening();
        self.manager.stop();
        self.wait_idle();
    }
    fn events(&self) -> Vec<JobEvent> {
        self.out.events.lock().unwrap().clone()
    }
}

fn chunks_between(sc: &Scenario, from_s: f64, to_s: f64) -> Vec<AudioChunk> {
    sc.chunks(20, Track::Mic)
        .into_iter()
        .filter(|c| c.t0 >= from_s - 1e-9 && c.t0 < to_s - 1e-9)
        .collect()
}

// ------------------------------------------------------------------ tests

#[test]
fn final_revisions_wait_for_cleaning_except_when_injected() {
    let seg = |state| JobEvent::SegmentUpdated {
        job_id: "j".into(),
        segment: ta_core::transcript::Segment {
            id: 1,
            rev: 1,
            state,
            track: Track::Mic,
            speaker: None,
            words: vec![ta_core::transcript::Word::new("salut", 0.0, 0.3)],
            stable_len: 1,
            edits: vec![],
        },
    };
    use ta_core::transcript::SegmentState::*;
    let at_end = MachineConfig::default();
    assert!(dictation_events(&seg(Provisional), &at_end).is_empty());
    assert!(dictation_events(&seg(Final), &at_end).is_empty());
    assert_eq!(dictation_events(&seg(Cleaned), &at_end).len(), 1);
    assert_eq!(dictation_events(&seg(Sealed), &at_end).len(), 1);
    let live = MachineConfig {
        policy: InjectionPolicy::LiveTyping,
        ..MachineConfig::default()
    };
    assert_eq!(dictation_events(&seg(Provisional), &live).len(), 1);
    assert_eq!(dictation_events(&seg(Final), &live).len(), 1);
    let erase = JobEvent::ErasePreviousInjection {
        job_id: "j".into(),
        segment_id: 2,
    };
    assert_eq!(
        dictation_events(&erase, &at_end),
        vec![DictationEvent::Erase]
    );
}

#[test]
fn start_stop_shows_revisions_and_injects_at_the_end() {
    let sc = Scenario::new().say(0.4, "on doit push@en la feature@en");
    let h = harness(SimLoader::new(sc.clone()), InjectionPolicy::AtEnd);
    h.manager.configure(true, LanguageProfile::French, 0.5);
    h.wait_ready();
    h.session(sc.chunks(20, Track::Mic), true);

    let events = h.events();
    let mut view = TranscriptView::new();
    let mut states = Vec::new();
    for e in &events {
        if let Some(s) = e.segment() {
            assert_eq!(e.segment().map(|s| s.id), Some(1));
            states.push(s.state);
            view.apply(e);
        }
    }
    use ta_core::transcript::SegmentState::*;
    // Provisional revisions superseded before being read are dropped (the
    // output queue keeps only the latest), so on a loaded machine the first
    // one delivered may already be final: only the order is guaranteed.
    assert!(states.is_sorted(), "{states:?}");
    assert!(states.contains(&Cleaned), "{states:?}");
    assert_eq!(states.last(), Some(&Sealed));
    assert_eq!(view.text(true), "on doit push la feature");
    assert!(events.iter().all(|e| matches!(
        e,
        JobEvent::SegmentUpdated { job_id, .. } if job_id == "live-1"
    )));
    // Injected once, at the end, normalised.
    assert_eq!(h.field.text(), "On doit push la feature ");
    let injections = h.out.injections.lock().unwrap().clone();
    assert_eq!(injections.len(), 1);
    assert_eq!(injections[0].job_id, "live-1");
    // Preview: shown while listening, hidden at the end.
    let previews = h.out.previews.lock().unwrap().clone();
    assert_eq!(
        previews.first(),
        Some(&Some(session::LISTENING_PREVIEW.into()))
    );
    assert_eq!(previews.last(), Some(&None));
    assert!(previews.contains(&Some("on doit push la feature".into())));
    // Status went through every phase.
    let phases: Vec<&str> = h
        .out
        .statuses
        .lock()
        .unwrap()
        .iter()
        .map(|s| match s.session {
            SessionStatus::Idle => "idle",
            SessionStatus::Starting { .. } => "starting",
            SessionStatus::Listening { .. } => "listening",
            SessionStatus::Finishing { .. } => "finishing",
        })
        .collect::<Vec<_>>()
        .into_iter()
        .fold(Vec::new(), |mut acc, p| {
            if acc.last() != Some(&p) {
                acc.push(p);
            }
            acc
        });
    assert_eq!(
        phases,
        ["idle", "starting", "listening", "finishing", "idle"]
    );
}

#[test]
fn ui_session_does_not_inject() {
    let sc = Scenario::new().say(0.4, "bonjour à tous");
    let h = harness(SimLoader::new(sc.clone()), InjectionPolicy::AtEnd);
    h.manager.configure(false, LanguageProfile::French, 0.5);
    h.session(sc.chunks(20, Track::Mic), false);
    assert!(h.field.actions().is_empty());
    assert!(h.out.previews.lock().unwrap().is_empty());
    assert!(h.events().iter().any(|e| e.segment().is_some()));
}

#[test]
fn a_finished_session_reports_its_segments_once() {
    let sc = Scenario::new().say(0.4, "rappeler l'hôtel demain");
    let h = harness(SimLoader::new(sc.clone()), InjectionPolicy::AtEnd);
    h.manager.configure(false, LanguageProfile::French, 0.5);
    h.session(sc.chunks(20, Track::Mic), false);
    let finished = h.out.finished.lock().unwrap().clone();
    assert_eq!(finished.len(), 1);
    let record = &finished[0];
    assert_eq!(record.job_id, "live-1");
    assert_eq!(record.profile, LanguageProfile::French);
    assert!(!record.failed);
    assert!(record.started_ms > 0);
    let text: Vec<String> = record.segments.iter().map(|s| s.clean()).collect();
    assert_eq!(text.join(" "), "rappeler l'hôtel demain");
    // What the library makes of it (see `crate::library`).
    let t = crate::library::dictation_transcript(record).expect("a transcript");
    assert_eq!(t.source, ta_core::transcript::SourceKind::Dictation);
    assert_eq!(t.segments.len(), 1);
}

#[test]
fn shortcut_press_and_release_drive_the_session_only_when_armed() {
    let sc = Scenario::new().say(0.4, "réserve la salle B");
    let h = harness(SimLoader::new(sc.clone()), InjectionPolicy::AtEnd);
    let mut tracker = ShortcutTracker::new(ShortcutMode::PushToTalk);

    // Not armed: the shortcut is ignored.
    let t = tracker.on_key(KeyState::Pressed).unwrap();
    assert!(!apply_trigger(&h.manager, t));
    let t = tracker.on_key(KeyState::Released).unwrap();
    assert!(!apply_trigger(&h.manager, t));
    assert_eq!(h.manager.status().session, SessionStatus::Idle);

    h.manager.configure(true, LanguageProfile::French, 0.5);
    h.wait_ready();
    h.sources
        .0
        .lock()
        .unwrap()
        .push_back(sc.chunks(20, Track::Mic));
    let t = tracker.on_key(KeyState::Pressed).unwrap();
    assert!(apply_trigger(&h.manager, t));
    // Auto-repeat while held does nothing.
    assert_eq!(tracker.on_key(KeyState::Pressed), None);
    h.wait_listening();
    let t = tracker.on_key(KeyState::Released).unwrap();
    assert!(apply_trigger(&h.manager, t));
    h.wait_idle();
    assert_eq!(h.field.text(), "Réserve la salle B ");
}

#[test]
fn start_while_loading_waits_and_stop_cancels_it() {
    let sc = Scenario::new().say(0.4, "bonjour");
    let (tx, rx): (Sender<()>, Receiver<()>) = channel();
    let mut loader = SimLoader::new(sc.clone());
    loader.gate = Some(Mutex::new(rx));
    let h = harness(loader, InjectionPolicy::AtEnd);
    h.manager.configure(false, LanguageProfile::French, 0.5);

    // Pressed and released while loading: nothing starts.
    let st = h.manager.start(true);
    assert!(st.start_pending);
    assert!(matches!(st.engines, EngineStatus::Loading { .. }));
    let st = h.manager.stop();
    assert!(!st.start_pending);
    tx.send(()).unwrap();
    h.wait_ready();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(h.manager.status().session, SessionStatus::Idle);

    // Profile change: engines dropped; a start loads and then starts.
    h.manager.configure(false, LanguageProfile::English, 0.5);
    assert_eq!(h.manager.status().engines, EngineStatus::Idle);
    h.sources
        .0
        .lock()
        .unwrap()
        .push_back(sc.chunks(20, Track::Mic));
    h.manager.start(false);
    tx.send(()).unwrap();
    h.wait_listening();
    h.manager.stop();
    h.wait_idle();
    assert!(h.events().iter().any(|e| e.segment().is_some()));
}

#[test]
fn a_new_chosen_configuration_reloads_the_engines() {
    let sc = Scenario::new().say(0.4, "bonjour");
    let loader = Arc::new(SimLoader::new(sc));
    let first = crate::engines::pick_models(
        &LanguageProfile::French,
        &crate::gpu::GpuLive::Unusable(crate::gpu::NO_GPU_BUILD.into()),
    )
    .unwrap();
    *loader.plan.lock().unwrap() = Some(first.clone());
    let out = Arc::new(Recorder::default());
    let manager = LiveManager::new(LiveDeps {
        loader: loader.clone(),
        sources: Arc::new(Sources::default()),
        output: out.clone(),
        status: out,
        injection: None,
    });
    let ready = |m: &LiveManager| matches!(m.status().engines, EngineStatus::Ready { .. });
    manager.configure(true, LanguageProfile::French, 0.5);
    wait_for("ready", || ready(&manager));
    // Same plan: the engines are kept.
    manager.configure(true, LanguageProfile::French, 0.3);
    assert!(ready(&manager));
    assert_eq!(*loader.loads.lock().unwrap(), 1);

    // Another configuration chosen on the « Modèles » screen: reloaded.
    let mut second = first;
    second.batch.model_id = "other-final-model".into();
    *loader.plan.lock().unwrap() = Some(second.clone());
    manager.configure(true, LanguageProfile::French, 0.3);
    wait_for("reloaded", || {
        matches!(&manager.status().engines,
            EngineStatus::Ready { models, .. } if models.iter().any(|m| m.model_id == "other-final-model"))
    });
    assert_eq!(*loader.loads.lock().unwrap(), 2);
}

#[test]
fn erase_command_sends_backspaces_for_the_previous_injection() {
    let sc = Scenario::new()
        .say(0.4, "réserve la salle B")
        .say(3.4, "efface ça");
    let h = harness(SimLoader::new(sc.clone()), InjectionPolicy::AtEnd);
    h.manager.configure(true, LanguageProfile::French, 0.0);
    h.wait_ready();
    h.session(chunks_between(&sc, 0.0, 3.2), true);
    assert_eq!(h.field.text(), "Réserve la salle B ");
    // Second dictation: only "efface ça".
    h.session(chunks_between(&sc, 3.2, 10.0), true);
    let events = h.events();
    let erase = events
        .iter()
        .position(
            |e| matches!(e, JobEvent::ErasePreviousInjection { job_id, .. } if job_id == "live-2"),
        )
        .expect("erase signal forwarded");
    // The erase signal precedes the cleaned revision of its segment.
    let cleaned = events
        .iter()
        .position(|e| {
            matches!(e, JobEvent::SegmentUpdated { job_id, segment }
                if job_id == "live-2" && segment.state == ta_core::transcript::SegmentState::Cleaned)
        })
        .unwrap();
    assert!(erase < cleaned);
    assert_eq!(h.field.text(), "");
    assert_eq!(
        h.field.actions().last(),
        Some(&InjectionAction::Backspace(
            "Réserve la salle B ".chars().count()
        ))
    );
}

#[test]
fn erase_inside_one_dictation_drops_the_buffered_utterance() {
    let sc = Scenario::new()
        .say(0.4, "réserve la salle B")
        .say(3.4, "efface ça")
        .say(5.4, "réserve la salle C");
    let h = harness(SimLoader::new(sc.clone()), InjectionPolicy::AtEnd);
    h.manager.configure(true, LanguageProfile::French, 0.0);
    h.wait_ready();
    h.session(sc.chunks(20, Track::Mic), true);
    assert_eq!(h.field.text(), "Réserve la salle C ");
}

#[test]
fn warnings_and_failures_are_forwarded() {
    let sc = Scenario::new().say(0.4, "bonjour");
    let h = harness(SimLoader::new(sc.clone()), InjectionPolicy::AtEnd);
    h.manager.configure(false, LanguageProfile::French, 0.5);
    // A source at the wrong rate: the pipeline drops it and warns.
    let bad: Vec<AudioChunk> = sc
        .chunks(20, Track::Mic)
        .into_iter()
        .map(|c| AudioChunk {
            sample_rate: 44_100,
            ..c
        })
        .collect();
    h.session(bad, false);
    assert!(h.events().iter().any(|e| matches!(
        e,
        JobEvent::Warning {
            warning: JobWarning::UnsupportedAudio {
                sample_rate: 44_100
            },
            ..
        }
    )));
    // No microphone: the session fails with a French message.
    h.manager.start(false);
    h.wait_for_error();
    let st = h.manager.status();
    assert!(st.last_error.unwrap().contains("Aucun micro"));
    assert_eq!(st.session, SessionStatus::Idle);
}

#[test]
fn missing_models_fail_the_start_with_the_loader_message() {
    let sc = Scenario::new();
    let mut loader = SimLoader::new(sc);
    loader.fail =
        Some("Le modèle « X » est introuvable. Téléchargez-le depuis l'écran « Modèles ».".into());
    let h = harness(loader, InjectionPolicy::AtEnd);
    h.manager.start(true);
    h.wait_for_error();
    let st = h.manager.status();
    assert!(
        matches!(st.engines, EngineStatus::Failed { ref error } if error.contains("« Modèles »"))
    );
    assert!(st.last_error.unwrap().contains("introuvable"));
}

#[test]
fn local_llm_removes_self_repairs_in_clean_mode_only() {
    let sc = Scenario::new().say(0.4, "rendez-vous lundi non pardon mardi");
    let llm = Arc::new(SimSelfRepairLlm::default());
    let h = harness(
        SimLoader::new(sc.clone()).with_llm(llm.clone()),
        InjectionPolicy::AtEnd,
    );
    // « Précis »: the LLM cleans every sentence during the dictation.
    h.manager.configure(true, LanguageProfile::French, 1.0);
    h.wait_ready();
    let st = h.manager.status();
    assert_eq!(st.correction, CorrectionMode::Clean, "default mode");
    assert!(matches!(
        st.engines,
        EngineStatus::Ready {
            cleaning: CleaningStatus::Llm { .. },
            ..
        }
    ));
    h.session(sc.chunks(20, Track::Mic), true);
    assert_eq!(h.field.text(), "Rendez-vous mardi ");
    assert!(*llm.calls.lock().unwrap() >= 1);

    // « Brut »: word for word, the LLM is not asked.
    let calls = *llm.calls.lock().unwrap();
    h.manager.set_correction(CorrectionMode::Raw).unwrap();
    h.session(sc.chunks(20, Track::Mic), true);
    assert_eq!(
        h.field.text(),
        "Rendez-vous mardi Rendez-vous lundi non pardon mardi "
    );
    assert_eq!(*llm.calls.lock().unwrap(), calls);
    // « Reformulé » is refused and changes nothing.
    assert!(h.manager.set_correction(CorrectionMode::Rewrite).is_err());
    assert_eq!(h.manager.status().correction, CorrectionMode::Raw);
}

#[test]
fn without_llm_the_rules_still_clean() {
    let sc = Scenario::new().say(0.4, "euh rendez-vous lundi non pardon mardi");
    let h = harness(SimLoader::new(sc.clone()), InjectionPolicy::AtEnd);
    h.manager.configure(true, LanguageProfile::French, 1.0);
    h.wait_ready();
    assert!(matches!(
        h.manager.status().engines,
        EngineStatus::Ready {
            cleaning: CleaningStatus::RulesOnly { .. },
            ..
        }
    ));
    h.session(sc.chunks(20, Track::Mic), true);
    // The filler goes, the self-repair needs the LLM.
    assert_eq!(h.field.text(), "Rendez-vous lundi non pardon mardi ");
}

#[test]
fn escape_cancels_the_dictation_and_injects_nothing() {
    let sc = Scenario::new().say(0.4, "réserve la salle B");
    let h = harness(SimLoader::new(sc.clone()), InjectionPolicy::AtEnd);
    let mut tracker = ShortcutTracker::new(ShortcutMode::PushToTalk);
    h.manager.configure(true, LanguageProfile::French, 0.5);
    h.wait_ready();
    h.sources
        .0
        .lock()
        .unwrap()
        .push_back(sc.chunks(20, Track::Mic));
    let t = tracker.on_key(KeyState::Pressed).unwrap();
    assert!(apply_trigger(&h.manager, t));
    h.wait_listening();
    // Let the pipeline see the speech, then Escape while the key is held.
    wait_for("a revision", || {
        h.events().iter().any(|e| e.segment().is_some())
    });
    let t = tracker.cancel().unwrap();
    assert!(apply_trigger(&h.manager, t));
    h.wait_idle();
    // The release that follows does nothing.
    assert_eq!(tracker.on_key(KeyState::Released), None);
    assert_eq!(h.field.text(), "");
    assert!(h.field.actions().is_empty(), "{:?}", h.field.actions());
    assert!(h.out.injections.lock().unwrap().is_empty());
    assert_eq!(h.out.previews.lock().unwrap().last(), Some(&None));
    assert!(h.manager.status().last_error.is_none());

    // The next dictation works normally.
    h.session(sc.chunks(20, Track::Mic), true);
    assert_eq!(h.field.text(), "Réserve la salle B ");
}

#[test]
fn a_missing_microphone_falls_back_to_the_default_with_a_notice() {
    let sc = Scenario::new().say(0.4, "bonjour");
    let h = harness(SimLoader::new(sc.clone()), InjectionPolicy::AtEnd);
    h.manager.configure(false, LanguageProfile::French, 0.5);

    // The chosen microphone is there: no notice.
    let usb = MicChoice {
        id: USB_MIC.into(),
        name: "Micro USB".into(),
    };
    assert_eq!(h.manager.set_mic(Some(usb.clone())).mic, Some(usb));
    h.session(sc.chunks(20, Track::Mic), false);
    assert_eq!(h.manager.status().mic_notice, None);

    // Unplugged: the default one is used and the user is told.
    let airpods = MicChoice {
        id: "wasapi:airpods".into(),
        name: "Casque (AirPods Mains libres)".into(),
    };
    h.manager.set_mic(Some(airpods));
    h.session(sc.chunks(20, Track::Mic), false);
    let st = h.manager.status();
    let notice = st.mic_notice.expect("fallback notice");
    assert!(
        notice.contains("AirPods") && notice.contains("par défaut"),
        "{notice}"
    );
    assert!(st.last_error.is_none());
    assert!(h.events().iter().any(|e| e.segment().is_some()));
    // Choosing another microphone clears the notice.
    assert_eq!(h.manager.set_mic(None).mic_notice, None);
}

#[test]
fn the_input_level_is_reported_while_listening() {
    let sc = Scenario::new().say(0.4, "bonjour à tous").with_tail(0.5);
    let h = harness(SimLoader::new(sc.clone()), InjectionPolicy::AtEnd);
    h.manager.configure(false, LanguageProfile::French, 0.5);
    h.session(sc.chunks(20, Track::Mic), false);
    // The source pushes faster than real time: at least the first window.
    let levels = h.out.levels.lock().unwrap().clone();
    assert!(!levels.is_empty());
    assert!(
        levels
            .iter()
            .all(|l| l.peak_db >= l.rms_db && l.peak_db <= 0.0)
    );
}

impl Harness {
    fn wait_for_error(&self) {
        wait_for("error", || self.manager.status().last_error.is_some());
        self.wait_idle();
    }
}

// --------------------------------------------------- real models (ignored)

#[cfg(feature = "asr-sherpa")]
mod real_models {
    use std::path::{Path, PathBuf};

    use ta_core::audio::ENGINE_SAMPLE_RATE;

    use super::*;
    use crate::engines::DiskLoader;

    fn read_wav(path: &Path) -> Vec<f32> {
        let mut r =
            hound::WavReader::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let spec = r.spec();
        let ch = usize::from(spec.channels);
        let x: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Float => r.samples::<f32>().map(Result::unwrap).collect(),
            hound::SampleFormat::Int => {
                let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
                r.samples::<i32>()
                    .map(|s| s.unwrap() as f32 * scale)
                    .collect()
            }
        };
        let mono: Vec<f32> = x
            .chunks(ch)
            .map(|f| f.iter().sum::<f32>() / f.len() as f32)
            .collect();
        ta_asr::resample::resample(&mono, spec.sample_rate, ENGINE_SAMPLE_RATE)
    }

    /// 0.5 s silence, the sentence, 1.5 s silence, the sentence again, 2 s.
    fn two_utterances(speech: &[f32]) -> (Vec<AudioChunk>, f64) {
        let sr = ENGINE_SAMPLE_RATE as usize;
        let mut audio = vec![0.0; sr / 2];
        audio.extend_from_slice(speech);
        audio.extend(vec![0.0; sr * 3 / 2]);
        let second = audio.len() as f64 / sr as f64;
        audio.extend_from_slice(speech);
        audio.extend(vec![0.0; sr * 2]);
        let chunks = audio
            .chunks(sr / 50)
            .enumerate()
            .map(|(i, c)| AudioChunk {
                track: Track::Mic,
                sample_rate: ENGINE_SAMPLE_RATE,
                t0: i as f64 * 0.02,
                samples: c.to_vec(),
            })
            .collect();
        (chunks, second)
    }

    fn run(profile: LanguageProfile) -> (String, Vec<ta_core::transcript::Segment>, f64) {
        let root = PathBuf::from(std::env::var_os("TA_MODELS_DIR").expect("TA_MODELS_DIR"));
        let wav = std::env::var_os("TA_TEST_WAV_FR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("parakeet-tdt-0.6b-v3/test_wavs/fr.wav"));
        let (chunks, second) = two_utterances(&read_wav(&wav));
        let out = Arc::new(Recorder::default());
        let field = Arc::new(FieldSink::new(InjectionPolicy::AtEnd));
        let sources = Arc::new(Sources::default());
        sources.0.lock().unwrap().push_back(chunks);
        let manager = LiveManager::new(LiveDeps {
            loader: Arc::new(DiskLoader::new(
                Some(root),
                None,
                Arc::new(crate::gpu::LiveGpu::system()),
            )),
            sources,
            output: out.clone(),
            status: out.clone(),
            injection: Some(field.clone()),
        });
        let h = Harness {
            manager,
            out,
            field,
            sources: Arc::new(Sources::default()),
        };
        h.manager.configure(true, profile, 0.5);
        let deadline = Instant::now() + Duration::from_secs(300);
        while !matches!(h.manager.status().engines, EngineStatus::Ready { .. }) {
            if let EngineStatus::Failed { error } = h.manager.status().engines {
                panic!("{error}");
            }
            assert!(Instant::now() < deadline, "engines not loaded");
            std::thread::sleep(Duration::from_millis(50));
        }
        let t = Instant::now();
        h.manager.start(true);
        h.wait_listening();
        h.manager.stop();
        let deadline = Instant::now() + Duration::from_secs(300);
        while h.manager.status().session != SessionStatus::Idle {
            assert!(Instant::now() < deadline, "session did not finish");
            std::thread::sleep(Duration::from_millis(20));
        }
        eprintln!("session processed in {:?}", t.elapsed());
        let mut view = TranscriptView::new();
        for e in h.events() {
            if let JobEvent::Warning { warning, .. } = &e {
                eprintln!("warning: {warning:?}");
            }
            view.apply(&e);
        }
        let segs: Vec<_> = view
            .segments()
            .filter(|s| !s.words.is_empty())
            .cloned()
            .collect();
        eprintln!(
            "verbatim:\n{}\ninjected: {:?}",
            view.text(false),
            h.field.text()
        );
        (h.field.text(), segs, second)
    }

    fn check(profile: LanguageProfile) {
        let (injected, segs, second) = run(profile);
        assert!(segs.len() >= 2, "{segs:?}");
        assert!(!injected.trim().is_empty());
        // Stream time: the last segment starts within the second sentence.
        let last = segs.last().unwrap();
        assert!(
            last.t0().unwrap() >= second - 0.3,
            "{:?} < {second}",
            last.t0()
        );
        assert!(segs[0].t1().unwrap() <= second);
    }

    #[test]
    #[ignore = "needs TA_MODELS_DIR with silero-vad-v6, nemotron-3.5-asr-streaming-0.6b, parakeet-tdt-0.6b-v3"]
    fn wav_through_real_engines_french() {
        check(LanguageProfile::French);
    }

    #[test]
    #[ignore = "needs TA_MODELS_DIR with silero-vad-v6, nemotron-3.5-asr-streaming-0.6b (kyutai-stt-1b-en_fr instead in the GPU build on an NVIDIA GPU), qwen3-asr-0.6b"]
    fn wav_through_real_engines_mixed() {
        check(LanguageProfile::FrEnMixed);
    }
}
