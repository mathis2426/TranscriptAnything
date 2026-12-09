//! Real live dictation: push-to-talk shortcut → microphone (`ta-audio`) →
//! `LivePipeline` with the engines (`ta-asr`: sherpa-onnx on the CPU, Kyutai
//! on the NVIDIA GPU in the GPU build, see [`crate::gpu`]) → segment
//! revisions in the Dictation screen → text injected into the focused
//! application (`ta-dictate`).
//!
//! Tauri events (main window):
//! * `live://status` — [`LiveStatus`] on every change (engines loading /
//!   ready / failed, session starting / listening / finishing, errors);
//! * `live://job-event` — every `ta_core::job::JobEvent` of the session
//!   (`segment_updated`, `warning`, `erase_previous_injection`, `failed`);
//! * `live://injection` — [`InjectionReport`] after each injection;
//! * `live://level` — [`settings::AudioLevel`] of the microphone, 10 times a
//!   second while listening.
//!
//! The preview window gets `dictation://preview` (see [`crate::overlay`]) for
//! shortcut sessions, and `dictation://correction` when the correction mode
//! changes. Commands: `live_status`, `live_configure`, `live_start`,
//! `live_stop`, `live_models`, `live_microphones`, `live_set_mic`,
//! `live_set_correction`.
//!
//! The microphone and the correction mode are saved in
//! `<config>/live-settings.json` ([`settings::LiveSettings`]).

pub mod manager;
pub mod session;
pub mod settings;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;
use ta_audio::MicSource;
use ta_core::audio::AudioSource;
use ta_core::job::JobEvent;
use ta_core::lang::LanguageProfile;
use ta_dictate::DictationTrigger;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use crate::engines::{DiskLoader, ModelPresence};
use crate::gpu::LiveGpu;
pub use manager::{
    LiveDeps, LiveManager, LiveStatus, OpenedSource, SessionStatus, SourceFactory, StatusOutput,
};
pub use session::{InjectionReport, InjectionSink, LiveOutput, SessionRecord};
use settings::{
    AudioLevel, CorrectionMode, LiveSettings, MicChoice, MicrophoneInfo, open_with_fallback,
};

pub const STATUS_EVENT: &str = "live://status";
pub const JOB_EVENT: &str = "live://job-event";
pub const INJECTION_EVENT: &str = "live://injection";
pub const LEVEL_EVENT: &str = "live://level";
/// To the preview window: the correction mode changed (payload: the mode).
pub const CORRECTION_EVENT: &str = "dictation://correction";
const MAIN_WINDOW: &str = "main";

/// Managed state.
pub struct LiveState {
    manager: LiveManager,
    models_root: Option<PathBuf>,
    config_dir: Option<PathBuf>,
    gpu: Arc<LiveGpu>,
}

struct TauriOutput<R: Runtime>(AppHandle<R>);

impl<R: Runtime> TauriOutput<R> {
    fn emit<S: Serialize + Clone>(&self, event: &str, payload: S) {
        if let Err(e) = self.0.emit_to(MAIN_WINDOW, event, payload) {
            eprintln!("live: cannot emit {event}: {e}");
        }
    }
}

impl<R: Runtime> LiveOutput for TauriOutput<R> {
    fn job_event(&self, event: &JobEvent) {
        self.emit(JOB_EVENT, event);
    }
    fn preview(&self, text: Option<String>) {
        if let Err(e) = crate::overlay::preview(&self.0, text) {
            eprintln!("live: preview window: {e}");
        }
    }
    fn injection(&self, report: &InjectionReport) {
        self.emit(INJECTION_EVENT, report);
    }
    fn level(&self, level: &AudioLevel) {
        self.emit(LEVEL_EVENT, level);
    }

    fn session_finished(&self, record: &SessionRecord) {
        crate::library::on_live_session(&self.0, record);
    }
}

impl<R: Runtime> StatusOutput for TauriOutput<R> {
    fn status(&self, status: &LiveStatus) {
        self.emit(STATUS_EVENT, status);
        // Escape cancels a dictation injected in another application: it is
        // a global shortcut only while such a session runs.
        let injecting = matches!(
            &status.session,
            SessionStatus::Starting { inject: true, .. }
                | SessionStatus::Listening { inject: true, .. }
        );
        crate::dictation::want_cancel_shortcut(&self.0, injecting);
    }
}

/// The chosen microphone (or the system default), opened for each session:
/// the OS shows the microphone as in use only while dictating.
struct SelectedMic;

impl SourceFactory for SelectedMic {
    fn open(&self, mic: Option<&MicChoice>) -> Result<OpenedSource, String> {
        open_with_fallback(mic, |selector| MicSource::new(selector.clone()))
            .map(|(m, notice)| (Box::new(m) as Box<dyn AudioSource>, notice))
    }
}

/// Registers the live state. Call after [`crate::dictation::setup`] (the
/// injection machine is shared with it).
pub fn setup<R: Runtime>(app: &AppHandle<R>) {
    let models_root = crate::models::resolve_models_dir(
        std::env::var_os(crate::models::MODELS_DIR_ENV),
        app.path().app_data_dir().ok(),
    )
    .ok()
    .map(|d| d.path);
    let config_dir = app.path().app_config_dir().ok();
    let injection = app
        .try_state::<crate::dictation::Dictation>()
        .map(|d| d.injection_sink());
    let output = Arc::new(TauriOutput(app.clone()));
    let gpu = Arc::new(LiveGpu::system());
    if gpu.build().cuda || gpu.build().whisper_cuda {
        // GPU build: detect the card now (DXGI + NVML, a fraction of a
        // second) rather than in the first command that needs it.
        let gpu = Arc::clone(&gpu);
        let _ = std::thread::Builder::new()
            .name("ta-gpu-probe".into())
            .spawn(move || gpu.verdicts());
    }
    let manager = LiveManager::new(LiveDeps {
        loader: Arc::new(DiskLoader::new(
            models_root.clone(),
            config_dir.clone(),
            Arc::clone(&gpu),
        )),
        sources: Arc::new(SelectedMic),
        output: output.clone(),
        status: output,
        injection,
    });
    // Start on the profile of the configuration chosen on the « Modèles »
    // screen, so that its models are the ones loaded.
    if let Some(chosen) = crate::engines::read_chosen(config_dir.as_deref())
        && chosen.profile.supports_live()
    {
        let status = manager.status();
        manager.configure(status.armed, chosen.profile, status.slider);
    }
    let settings = LiveSettings::load(config_dir.as_deref());
    manager.set_mic(settings.mic);
    if let Err(e) = manager.set_correction(settings.correction) {
        eprintln!("live: correction mode: {e}");
    }
    app.manage(LiveState {
        manager,
        models_root,
        config_dir,
        gpu,
    });
}

/// Dictation shortcut: when the live dictation is armed, press starts a
/// session that injects into the focused application, release stops it.
pub fn on_trigger<R: Runtime>(app: &AppHandle<R>, trigger: DictationTrigger) {
    if let Some(state) = app.try_state::<LiveState>() {
        apply_trigger(&state.manager, trigger);
    }
}

/// Shortcut trigger → session request. Returns whether the manager acted
/// (only when armed). A shortcut session injects into the focused app.
pub fn apply_trigger(manager: &LiveManager, trigger: DictationTrigger) -> bool {
    if !manager.is_armed() {
        return false;
    }
    match trigger {
        DictationTrigger::Start => manager.start(true),
        DictationTrigger::Stop => manager.stop(),
        DictationTrigger::Cancel => manager.cancel(),
    };
    true
}

/// Saves the microphone and the correction mode of `status`.
fn save_settings(state: &LiveState, status: &LiveStatus) {
    let settings = LiveSettings {
        mic: status.mic.clone(),
        correction: status.correction,
        ..LiveSettings::default()
    };
    if let Err(e) = settings.save(state.config_dir.as_deref()) {
        eprintln!("live: cannot save the settings: {e}");
    }
}

#[tauri::command]
pub fn live_status(state: State<'_, LiveState>) -> LiveStatus {
    state.manager.status()
}

/// Arms (or disarms) the shortcut, sets the profile and the latency slider.
/// Arming loads the engines in the background (`live://status` reports it).
#[tauri::command]
pub fn live_configure(
    state: State<'_, LiveState>,
    armed: bool,
    profile: LanguageProfile,
    slider: f32,
) -> LiveStatus {
    state.manager.configure(armed, profile, slider)
}

/// Starts a session from the UI. `inject` defaults to `false`: the text is
/// only shown in the Dictation screen (the app window has the focus).
#[tauri::command]
pub fn live_start(state: State<'_, LiveState>, inject: Option<bool>) -> LiveStatus {
    state.manager.start(inject.unwrap_or(false))
}

#[tauri::command]
pub fn live_stop(state: State<'_, LiveState>) -> LiveStatus {
    state.manager.stop()
}

/// The models `profile` needs (chosen configuration or catalog defaults),
/// and whether they are on disk.
#[tauri::command]
pub async fn live_models(
    state: State<'_, LiveState>,
    profile: LanguageProfile,
) -> Result<Vec<ModelPresence>, String> {
    let root = state.models_root.clone();
    let config_dir = state.config_dir.clone();
    let gpu = Arc::clone(&state.gpu);
    tauri::async_runtime::spawn_blocking(move || {
        let chosen = crate::engines::read_chosen(config_dir.as_deref());
        crate::engines::presence(root.as_deref(), &profile, chosen.as_ref(), &gpu.verdicts())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The input devices (microphones), the system default first.
#[tauri::command]
pub async fn live_microphones() -> Result<Vec<MicrophoneInfo>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let devices = ta_audio::list_devices().map_err(|e| e.to_string())?;
        Ok(settings::microphones(&devices))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Chooses the microphone of the next sessions (`null`: the system
/// default) and saves the choice.
#[tauri::command]
pub fn live_set_mic(state: State<'_, LiveState>, device: Option<MicChoice>) -> LiveStatus {
    let status = state.manager.set_mic(device);
    save_settings(&state, &status);
    status
}

/// Sets the correction mode (also from the preview window), saves it and
/// tells the preview window.
#[tauri::command]
pub fn live_set_correction<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, LiveState>,
    mode: CorrectionMode,
) -> Result<LiveStatus, String> {
    let status = state.manager.set_correction(mode)?;
    save_settings(&state, &status);
    if let Err(e) = app.emit(CORRECTION_EVENT, status.correction) {
        eprintln!("live: cannot emit {CORRECTION_EVENT}: {e}");
    }
    Ok(status)
}
