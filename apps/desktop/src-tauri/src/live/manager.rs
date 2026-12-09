//! Live session manager: engine loading (once, in the background), the
//! push-to-talk start/stop requests and the status shown by the UI.
//!
//! Every public method only takes a short lock and spawns threads: nothing
//! here blocks the caller (a Tauri command or the shortcut handler).
//!
//! Threads: `ta-live-load` (loads the engines of a profile), then per
//! session `ta-live-session` (see [`super::session`]).

use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use ta_core::audio::AudioSource;
use ta_core::cancel::CancelToken;
use ta_core::lang::LanguageProfile;
use ta_pipeline::{Cleaner, LlmCleaner, SessionMode};

use super::session::{
    InjectionSink, LiveOutput, Phase, SessionSpec, dictation_config, run_session,
};
use super::settings::{
    CorrectionMode, MicChoice, ModeCleaner, REWRITE_UNAVAILABLE, SharedCorrection,
};
use crate::engines::{EngineLoader, LoadedEngines, ModelPick};
use crate::llm::CleaningStatus;

/// A source opened for a session, with a French notice when the chosen
/// microphone was replaced by the default one.
pub type OpenedSource = (Box<dyn AudioSource>, Option<String>);

/// Opens the audio source of a session: the chosen microphone (`None`: the
/// system default), or the default one when it is gone.
pub trait SourceFactory: Send + Sync + 'static {
    fn open(&self, mic: Option<&MicChoice>) -> Result<OpenedSource, String>;
}

/// Receives every status change (`live://status` in the app).
pub trait StatusOutput: Send + Sync + 'static {
    fn status(&self, status: &LiveStatus);
}

/// State of the engines of the configured profile.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EngineStatus {
    Idle,
    Loading {
        /// 1-based step, 0 before the first model.
        step: usize,
        total: usize,
        /// Name of the model being loaded.
        current: Option<String>,
    },
    Ready {
        models: Vec<ModelPick>,
        /// Whether the local LLM cleans, or the rules only (and why).
        cleaning: CleaningStatus,
    },
    Failed {
        error: String,
    },
}

/// State of the current session.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    /// Engines ready, opening the microphone.
    Starting {
        job_id: String,
        inject: bool,
    },
    Listening {
        job_id: String,
        inject: bool,
    },
    /// Flushing the pipeline and injecting the text.
    Finishing {
        job_id: String,
        inject: bool,
    },
}

/// Payload of `live://status` and result of the `live_*` commands.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveStatus {
    /// The dictation shortcut starts a real session.
    pub armed: bool,
    pub profile: LanguageProfile,
    pub slider: f32,
    pub engines: EngineStatus,
    pub session: SessionStatus,
    /// A start was requested while the engines were loading: the session
    /// starts as soon as they are ready (unless stopped meanwhile).
    pub start_pending: bool,
    /// Last session error (French), cleared by the next session.
    pub last_error: Option<String>,
    /// Chosen microphone; `None`: the system default.
    pub mic: Option<MicChoice>,
    /// The chosen microphone was missing at the last session start and the
    /// default one was used (French), until a session opens it again.
    pub mic_notice: Option<String>,
    pub correction: CorrectionMode,
}

enum Slot {
    Idle,
    Loading {
        generation: u64,
        step: usize,
        total: usize,
        current: Option<String>,
    },
    Ready(Arc<LoadedEngines>),
    Failed(String),
}

struct Active {
    job_id: String,
    inject: bool,
    phase: Option<Phase>,
    stop: CancelToken,
    /// Escape: stop and inject nothing.
    cancel: CancelToken,
}

struct Inner {
    armed: bool,
    profile: LanguageProfile,
    slider: f32,
    slot: Slot,
    generation: u64,
    session: Option<Active>,
    pending_start: Option<bool>,
    last_error: Option<String>,
    next_job: u64,
    mic: Option<MicChoice>,
    mic_notice: Option<String>,
}

/// Everything the manager talks to.
pub struct LiveDeps {
    pub loader: Arc<dyn EngineLoader>,
    pub sources: Arc<dyn SourceFactory>,
    pub output: Arc<dyn LiveOutput>,
    pub status: Arc<dyn StatusOutput>,
    pub injection: Option<Arc<dyn InjectionSink>>,
}

#[derive(Clone)]
pub struct LiveManager {
    deps: Arc<LiveDeps>,
    inner: Arc<Mutex<Inner>>,
    /// Read by the cleaner of the running session at every utterance.
    correction: SharedCorrection,
}

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl LiveManager {
    pub fn new(deps: LiveDeps) -> Self {
        Self {
            deps: Arc::new(deps),
            inner: Arc::new(Mutex::new(Inner {
                armed: false,
                profile: LanguageProfile::default(),
                slider: 0.5,
                slot: Slot::Idle,
                generation: 0,
                session: None,
                pending_start: None,
                last_error: None,
                next_job: 1,
                mic: None,
                mic_notice: None,
            })),
            correction: SharedCorrection::new(CorrectionMode::Clean),
        }
    }

    fn snapshot(&self, inner: &Inner) -> LiveStatus {
        let engines = match &inner.slot {
            Slot::Idle => EngineStatus::Idle,
            Slot::Loading {
                step,
                total,
                current,
                ..
            } => EngineStatus::Loading {
                step: *step,
                total: *total,
                current: current.clone(),
            },
            Slot::Ready(e) => EngineStatus::Ready {
                models: e
                    .models
                    .as_ref()
                    .map(|m| m.all().into_iter().cloned().collect())
                    .unwrap_or_default(),
                cleaning: e.cleaning.status.clone(),
            },
            Slot::Failed(error) => EngineStatus::Failed {
                error: error.clone(),
            },
        };
        let session = match &inner.session {
            None => SessionStatus::Idle,
            Some(a) => {
                let (job_id, inject) = (a.job_id.clone(), a.inject);
                match a.phase {
                    None => SessionStatus::Starting { job_id, inject },
                    Some(Phase::Listening) => SessionStatus::Listening { job_id, inject },
                    Some(Phase::Finishing) => SessionStatus::Finishing { job_id, inject },
                }
            }
        };
        LiveStatus {
            armed: inner.armed,
            profile: inner.profile.clone(),
            slider: inner.slider,
            engines,
            session,
            start_pending: inner.pending_start.is_some(),
            last_error: inner.last_error.clone(),
            mic: inner.mic.clone(),
            mic_notice: inner.mic_notice.clone(),
            correction: self.correction.get(),
        }
    }

    pub fn status(&self) -> LiveStatus {
        self.snapshot(&lock(&self.inner))
    }

    fn publish(&self, inner: &Inner) -> LiveStatus {
        let status = self.snapshot(inner);
        self.deps.status.status(&status);
        status
    }

    pub fn is_armed(&self) -> bool {
        lock(&self.inner).armed
    }

    /// Sets the shortcut arming, the profile and the latency slider. Arming
    /// loads the engines of the profile in the background; a new profile
    /// drops the engines of the old one (a running session keeps its own).
    pub fn configure(&self, armed: bool, profile: LanguageProfile, slider: f32) -> LiveStatus {
        let mut inner = lock(&self.inner);
        inner.armed = armed;
        inner.slider = if slider.is_finite() {
            slider.clamp(0.0, 1.0)
        } else {
            0.5
        };
        if inner.profile != profile {
            inner.profile = profile;
            inner.slot = Slot::Idle;
            inner.generation += 1;
        }
        self.drop_outdated_engines(&mut inner);
        if armed {
            self.ensure_loading(&mut inner);
        }
        self.publish(&inner)
    }

    /// Starts a session (`inject`: text goes to the focused application).
    /// Waits for the engines if they are loading.
    pub fn start(&self, inject: bool) -> LiveStatus {
        let mut inner = lock(&self.inner);
        if inner.session.is_none() {
            self.drop_outdated_engines(&mut inner);
            match &inner.slot {
                Slot::Ready(engines) => {
                    let engines = Arc::clone(engines);
                    self.spawn_session(&mut inner, engines, inject);
                }
                _ => {
                    inner.pending_start = Some(inject);
                    self.ensure_loading(&mut inner);
                }
            }
        }
        self.publish(&inner)
    }

    /// Chooses the microphone of the next sessions (`None`: the system
    /// default).
    pub fn set_mic(&self, mic: Option<MicChoice>) -> LiveStatus {
        let mut inner = lock(&self.inner);
        if inner.mic != mic {
            inner.mic = mic;
            inner.mic_notice = None;
        }
        self.publish(&inner)
    }

    /// Sets the correction mode, applied from the next utterance (also in
    /// the running dictation). « Reformulé » is refused (not available).
    pub fn set_correction(&self, mode: CorrectionMode) -> Result<LiveStatus, String> {
        if !mode.available() {
            return Err(REWRITE_UNAVAILABLE.into());
        }
        self.correction.set(mode);
        Ok(self.publish(&lock(&self.inner)))
    }

    /// Escape: stops the session and injects nothing of it (text already
    /// injected sentence by sentence stays). Also cancels a pending start.
    pub fn cancel(&self) -> LiveStatus {
        let mut inner = lock(&self.inner);
        inner.pending_start = None;
        if let Some(a) = &inner.session {
            a.cancel.cancel();
            a.stop.cancel();
        }
        self.publish(&inner)
    }

    /// Stops the session (or cancels a pending start). Non-blocking: the
    /// session thread flushes the pipeline and injects the text.
    pub fn stop(&self) -> LiveStatus {
        let mut inner = lock(&self.inner);
        inner.pending_start = None;
        if let Some(a) = &inner.session {
            a.stop.cancel();
        }
        self.publish(&inner)
    }

    /// Drops ready engines that are not the ones the loader would load now
    /// (another configuration was chosen on the « Modèles » screen). A
    /// running session keeps its own engines.
    fn drop_outdated_engines(&self, inner: &mut Inner) {
        if let Slot::Ready(engines) = &inner.slot
            && let Some(plan) = self.deps.loader.plan(&inner.profile)
            && engines.models.as_ref() != Some(&plan)
        {
            inner.slot = Slot::Idle;
            inner.generation += 1;
        }
    }

    fn ensure_loading(&self, inner: &mut Inner) {
        if matches!(inner.slot, Slot::Loading { .. } | Slot::Ready(_)) {
            return;
        }
        inner.generation += 1;
        let generation = inner.generation;
        inner.slot = Slot::Loading {
            generation,
            step: 0,
            total: 3,
            current: None,
        };
        let profile = inner.profile.clone();
        let this = self.clone();
        std::thread::Builder::new()
            .name("ta-live-load".into())
            .spawn(move || this.load(generation, profile))
            .expect("spawn engine loader");
    }

    fn load(&self, generation: u64, profile: LanguageProfile) {
        let progress = |p: crate::engines::LoadProgress| {
            let mut inner = lock(&self.inner);
            if let Slot::Loading {
                generation: g,
                step,
                total,
                current,
            } = &mut inner.slot
                && *g == generation
            {
                *step = p.step;
                *total = p.total;
                *current = Some(p.name);
                self.publish(&inner);
            }
        };
        let result = self.deps.loader.load(&profile, &progress);
        let mut inner = lock(&self.inner);
        if inner.generation != generation {
            return; // The profile changed meanwhile: obsolete engines.
        }
        match result {
            Ok(engines) => {
                let engines = Arc::new(engines);
                inner.slot = Slot::Ready(Arc::clone(&engines));
                if let Some(inject) = inner.pending_start.take()
                    && inner.session.is_none()
                {
                    self.spawn_session(&mut inner, engines, inject);
                }
            }
            Err(error) => {
                inner.slot = Slot::Failed(error.clone());
                if inner.pending_start.take().is_some() {
                    inner.last_error = Some(error);
                }
            }
        }
        self.publish(&inner);
    }

    fn spawn_session(&self, inner: &mut Inner, engines: Arc<LoadedEngines>, inject: bool) {
        let job_id = format!("live-{}", inner.next_job);
        inner.next_job += 1;
        let stop = CancelToken::new();
        let cancel = CancelToken::new();
        inner.session = Some(Active {
            job_id: job_id.clone(),
            inject,
            phase: None,
            stop: stop.clone(),
            cancel: cancel.clone(),
        });
        inner.last_error = None;
        let config = dictation_config(&job_id, &inner.profile, inner.slider);
        let this = self.clone();
        std::thread::Builder::new()
            .name("ta-live-session".into())
            .spawn(move || {
                let outcome =
                    this.session_body(&job_id, config, &engines, inject, (&stop, &cancel));
                let mut inner = lock(&this.inner);
                if inner.session.as_ref().is_some_and(|a| a.job_id == job_id) {
                    inner.session = None;
                }
                if let Err(e) = outcome {
                    inner.last_error = Some(e);
                }
                this.publish(&inner);
            })
            .expect("spawn live session");
    }

    fn session_body(
        &self,
        job_id: &str,
        config: ta_pipeline::LiveConfig,
        engines: &LoadedEngines,
        inject: bool,
        (stop, cancel): (&CancelToken, &CancelToken),
    ) -> Result<(), String> {
        // Rules (fillers, stutters, "efface ça"), then the local LLM when it
        // runs (self-repairs); « Brut » keeps the verbatim.
        let cleaner: Arc<dyn Cleaner> = Arc::new(ModeCleaner::new(
            self.correction.clone(),
            LlmCleaner::new(
                engines.cleaning.llm.clone(),
                SessionMode::Dictation.clean_mode(),
            ),
        ));
        let live_engines = engines.session_engines(config.vad_config(), cleaner)?;
        let mic = lock(&self.inner).mic.clone();
        let (source, notice) = self.deps.sources.open(mic.as_ref())?;
        {
            let mut inner = lock(&self.inner);
            if inner.mic_notice != notice {
                inner.mic_notice = notice;
                self.publish(&inner);
            }
        }
        let set_phase = |phase: Phase| {
            let mut inner = lock(&self.inner);
            if let Some(a) = inner.session.as_mut().filter(|a| a.job_id == job_id) {
                a.phase = Some(phase);
                self.publish(&inner);
            }
        };
        let outcome = run_session(
            SessionSpec {
                config,
                inject,
                preview: inject,
            },
            live_engines,
            source,
            Arc::clone(&self.deps.output),
            self.deps.injection.clone(),
            (stop, cancel),
            &set_phase,
        );
        outcome.error.map_or(Ok(()), Err)
    }
}
