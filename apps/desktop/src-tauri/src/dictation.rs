//! Dictation glue: global push-to-talk shortcut, injection commands and
//! preview window. The logic lives in `ta-dictate`; this module only wires it
//! to Tauri.
//!
//! Events emitted to the front end:
//! * `dictation://pressed` / `dictation://released`: start / stop of a
//!   dictation (push-to-talk: key down / key up; toggle mode: first / second
//!   press). Payload: [`ShortcutPayload`].
//! * `dictation://cancelled`: Escape pressed during a dictation (nothing is
//!   injected). Payload: [`ShortcutPayload`].
//! * `dictation://preview`: text of the preview window (see [`crate::overlay`]).
//!
//! Escape is a global shortcut only while a live dictation injects into
//! another application ([`want_cancel_shortcut`]), so that it is never taken
//! from the other applications otherwise.

use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use ta_dictate::{
    CANCEL_SHORTCUT, DEFAULT_SHORTCUT, DictationEvent, DictationTrigger, InjectionAction,
    InjectionMachine, InjectionPolicy, InjectionSettings, Injector, KeyState, ShortcutMode,
    ShortcutTracker, system_injector,
};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};

pub const PRESSED_EVENT: &str = "dictation://pressed";
pub const RELEASED_EVENT: &str = "dictation://released";
pub const CANCELLED_EVENT: &str = "dictation://cancelled";

/// Payload of `dictation://pressed` and `dictation://released`.
#[derive(Debug, Clone, Serialize)]
pub struct ShortcutPayload {
    pub mode: ShortcutMode,
}

/// Current dictation shortcut, as returned to the front end.
#[derive(Debug, Clone, Serialize)]
pub struct ShortcutInfo {
    /// Normalised accelerator, e.g. `shift+control+Space`.
    pub accelerator: String,
    pub mode: ShortcutMode,
    /// `false` if the OS refused the shortcut (already taken by another
    /// application).
    pub registered: bool,
}

struct ShortcutSlot {
    shortcut: Shortcut,
    tracker: ShortcutTracker,
    registered: bool,
}

/// Injection state: the policy machine (with its "efface ça" history) and the
/// injector options. Shared with blocking tasks.
struct Engine {
    machine: InjectionMachine,
    settings: InjectionSettings,
}

impl Engine {
    /// Feeds events to the machine and executes the resulting actions in the
    /// focused application. Blocking: call it from a blocking task.
    fn run(&mut self, events: Vec<DictationEvent>) -> Result<Vec<InjectionAction>, String> {
        let actions = self.machine.handle_all(events);
        if !actions.is_empty() {
            let mut injector =
                system_injector(&self.settings.injector).map_err(|e| e.to_string())?;
            injector.apply(&actions).map_err(|e| e.to_string())?;
        }
        Ok(actions)
    }
}

/// The injection machine seen by live sessions ([`crate::live`]): the
/// "efface ça" history is shared with the commands above.
struct SharedEngine(Arc<Mutex<Engine>>);

impl crate::live::InjectionSink for SharedEngine {
    fn machine_config(&self) -> ta_dictate::MachineConfig {
        *lock(&self.0).machine.config()
    }

    fn run(&self, events: Vec<DictationEvent>) -> Result<Vec<InjectionAction>, String> {
        lock(&self.0).run(events)
    }
}

/// Escape as a temporary global shortcut: `wanted` is the last request,
/// `registered` what the OS has.
struct CancelSlot {
    shortcut: Shortcut,
    wanted: bool,
    registered: bool,
}

/// Managed state of the dictation feature.
pub struct Dictation {
    engine: Arc<Mutex<Engine>>,
    shortcut: Mutex<ShortcutSlot>,
    cancel: Arc<Mutex<CancelSlot>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding the lock leaves plain data behind: keep going.
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Dictation {
    fn new() -> Self {
        let settings = InjectionSettings::default();
        Self {
            engine: Arc::new(Mutex::new(Engine {
                machine: InjectionMachine::new(settings.machine),
                settings,
            })),
            shortcut: Mutex::new(ShortcutSlot {
                shortcut: DEFAULT_SHORTCUT
                    .parse()
                    .expect("the default shortcut is a valid accelerator"),
                tracker: ShortcutTracker::new(ShortcutMode::default()),
                registered: false,
            }),
            cancel: Arc::new(Mutex::new(CancelSlot {
                shortcut: CANCEL_SHORTCUT
                    .parse()
                    .expect("the cancel shortcut is a valid accelerator"),
                wanted: false,
                registered: false,
            })),
        }
    }

    pub(crate) fn injection_sink(&self) -> Arc<dyn crate::live::InjectionSink> {
        Arc::new(SharedEngine(Arc::clone(&self.engine)))
    }

    fn shortcut_info(&self) -> ShortcutInfo {
        let slot = lock(&self.shortcut);
        ShortcutInfo {
            accelerator: slot.shortcut.into_string(),
            mode: slot.tracker.mode(),
            registered: slot.registered,
        }
    }

    /// Runs `f` on the engine in a blocking task (injection sleeps while the
    /// target application reads the clipboard). The engine lock also
    /// serialises injections.
    async fn with_engine<T, F>(&self, f: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&mut Engine) -> Result<T, String> + Send + 'static,
    {
        let engine = Arc::clone(&self.engine);
        tauri::async_runtime::spawn_blocking(move || f(&mut lock(&engine)))
            .await
            .map_err(|e| e.to_string())?
    }
}

fn emit_trigger<R: Runtime>(app: &AppHandle<R>, trigger: DictationTrigger, mode: ShortcutMode) {
    let event = match trigger {
        DictationTrigger::Start => PRESSED_EVENT,
        DictationTrigger::Stop => RELEASED_EVENT,
        DictationTrigger::Cancel => CANCELLED_EVENT,
    };
    if let Err(e) = app.emit(event, ShortcutPayload { mode }) {
        eprintln!("dictation: cannot emit {event}: {e}");
    }
    // Real dictation, when armed in the Dictation screen.
    crate::live::on_trigger(app, trigger);
}

/// Handler of the global-shortcut plugin (called for every registered
/// shortcut, on press and on release).
fn on_shortcut<R: Runtime>(app: &AppHandle<R>, shortcut: &Shortcut, event: ShortcutEvent) {
    let state = app.state::<Dictation>();
    let is_cancel = lock(&state.cancel).shortcut == *shortcut;
    let (trigger, mode) = {
        let mut slot = lock(&state.shortcut);
        if is_cancel {
            if event.state != ShortcutState::Pressed {
                return;
            }
            // Also cancels a session already finishing (key released).
            slot.tracker.cancel();
            (Some(DictationTrigger::Cancel), slot.tracker.mode())
        } else if slot.shortcut != *shortcut {
            return;
        } else {
            let key = match event.state {
                ShortcutState::Pressed => KeyState::Pressed,
                ShortcutState::Released => KeyState::Released,
            };
            (slot.tracker.on_key(key), slot.tracker.mode())
        }
    };
    if let Some(trigger) = trigger {
        emit_trigger(app, trigger, mode);
    }
}

/// Registers (or unregisters) Escape as a global shortcut. Called on every
/// live status change; returns at once. The OS call runs on its own thread:
/// the plugin performs it on the main thread, which may be waiting for a
/// lock held by the caller.
pub fn want_cancel_shortcut<R: Runtime>(app: &AppHandle<R>, wanted: bool) {
    let Some(state) = app.try_state::<Dictation>() else {
        return;
    };
    let slot = Arc::clone(&state.cancel);
    {
        let mut s = lock(&slot);
        if s.wanted == wanted {
            return;
        }
        s.wanted = wanted;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("ta-cancel-key".into())
        .spawn(move || {
            // Serialised by the lock; the last request wins.
            let mut s = lock(&slot);
            if s.wanted == s.registered {
                return;
            }
            let gs = app.global_shortcut();
            let result = if s.wanted {
                gs.register(s.shortcut)
            } else {
                gs.unregister(s.shortcut)
            };
            match result {
                Ok(()) => s.registered = s.wanted,
                Err(e) => {
                    eprintln!("dictation: Escape shortcut: {e}");
                    // Unregistering failed: it is not ours any more.
                    if !s.wanted {
                        s.registered = false;
                    }
                }
            }
        });
    if let Err(e) = spawned {
        eprintln!("dictation: cannot spawn the Escape shortcut thread: {e}");
    }
}

/// Registers the plugin and the default shortcut. A shortcut already taken by
/// another application is not fatal: the app starts, `dictation_shortcut`
/// reports `registered: false` and the user can pick another one.
pub fn setup<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    app.manage(Dictation::new());
    app.plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(on_shortcut)
            .build(),
    )?;
    let state = app.state::<Dictation>();
    let mut slot = lock(&state.shortcut);
    match app.global_shortcut().register(slot.shortcut) {
        Ok(()) => slot.registered = true,
        Err(e) => eprintln!("dictation: cannot register {DEFAULT_SHORTCUT}: {e}"),
    }
    Ok(())
}

/// Injects a finished text in the focused application (clipboard + paste by
/// default), as one dictation. `policy` overrides the configured policy for
/// this call; for a single finished text every policy injects it at once.
/// Returns the executed actions.
#[tauri::command]
pub async fn dictation_inject(
    state: State<'_, Dictation>,
    text: String,
    policy: Option<InjectionPolicy>,
) -> Result<Vec<InjectionAction>, String> {
    state
        .with_engine(move |engine| {
            let saved = *engine.machine.config();
            if let Some(policy) = policy {
                engine
                    .machine
                    .set_config(ta_dictate::MachineConfig { policy, ..saved });
            }
            let result = engine.run(vec![
                DictationEvent::Start,
                DictationEvent::Cleaned {
                    segment_id: 0,
                    text,
                },
                DictationEvent::End,
            ]);
            engine.machine.set_config(saved);
            result
        })
        .await
}

/// Feeds one event of a live dictation (segment revisions, end, erase…) and
/// executes the resulting actions per the configured policy.
#[tauri::command]
pub async fn dictation_event(
    state: State<'_, Dictation>,
    event: DictationEvent,
) -> Result<Vec<InjectionAction>, String> {
    state
        .with_engine(move |engine| engine.run(vec![event]))
        .await
}

/// "Efface ça / scratch that" after injection: deletes the last injection
/// with Backspace (nothing if there is none). Returns the executed actions.
#[tauri::command]
pub async fn dictation_erase_last(
    state: State<'_, Dictation>,
) -> Result<Vec<InjectionAction>, String> {
    state
        .with_engine(|engine| engine.run(vec![DictationEvent::Erase]))
        .await
}

/// Cancels the last erase (re-injects the erased text).
#[tauri::command]
pub async fn dictation_undo_erase(
    state: State<'_, Dictation>,
) -> Result<Vec<InjectionAction>, String> {
    state
        .with_engine(|engine| engine.run(vec![DictationEvent::UndoErase]))
        .await
}

#[tauri::command]
pub async fn dictation_settings(state: State<'_, Dictation>) -> Result<InjectionSettings, String> {
    state.with_engine(|engine| Ok(engine.settings)).await
}

#[tauri::command]
pub async fn set_dictation_settings(
    state: State<'_, Dictation>,
    settings: InjectionSettings,
) -> Result<(), String> {
    state
        .with_engine(move |engine| {
            engine.settings = settings;
            engine.machine.set_config(settings.machine);
            Ok(())
        })
        .await
}

#[tauri::command]
pub fn dictation_shortcut(state: State<'_, Dictation>) -> ShortcutInfo {
    state.shortcut_info()
}

/// Replaces the dictation shortcut (e.g. `"Ctrl+Shift+Space"`, `"F9"`,
/// `"CommandOrControl+Alt+D"`) and optionally its mode. If the new shortcut
/// cannot be registered, the previous one is kept and an error is returned.
#[tauri::command]
pub fn set_dictation_shortcut<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, Dictation>,
    accelerator: String,
    mode: Option<ShortcutMode>,
) -> Result<ShortcutInfo, String> {
    let new: Shortcut = accelerator
        .parse()
        .map_err(|e| format!("invalid shortcut {accelerator:?}: {e}"))?;
    let gs = app.global_shortcut();
    let stopped = {
        let mut slot = lock(&state.shortcut);
        if new != slot.shortcut || !slot.registered {
            if slot.registered {
                // Ignore errors: it may have been unregistered behind our back.
                let _ = gs.unregister(slot.shortcut);
                slot.registered = false;
            }
            if let Err(e) = gs.register(new) {
                slot.registered = gs.register(slot.shortcut).is_ok();
                return Err(format!("cannot register {accelerator:?}: {e}"));
            }
            slot.shortcut = new;
            slot.registered = true;
        }
        let mode = mode.unwrap_or(slot.tracker.mode());
        let stopped = slot.tracker.set_mode(mode);
        stopped.map(|t| (t, mode))
    };
    // A dictation running on the old shortcut is stopped.
    if let Some((trigger, mode)) = stopped {
        emit_trigger(&app, trigger, mode);
    }
    Ok(state.shortcut_info())
}

/// Shows `text` in the floating preview window without taking the focus, or
/// hides the window when `text` is `null`.
#[tauri::command]
pub fn dictation_preview<R: Runtime>(
    app: AppHandle<R>,
    text: Option<String>,
) -> Result<(), String> {
    crate::overlay::preview(&app, text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_shortcut_parses_and_differs_from_the_dictation_one() {
        let state = Dictation::new();
        let cancel = lock(&state.cancel).shortcut;
        assert_eq!(cancel, CANCEL_SHORTCUT.parse::<Shortcut>().unwrap());
        assert_ne!(cancel, lock(&state.shortcut).shortcut);
    }

    #[test]
    fn default_shortcut_parses() {
        let state = Dictation::new();
        let info = state.shortcut_info();
        assert_eq!(info.mode, ShortcutMode::PushToTalk);
        assert!(!info.registered);
        let parsed: Shortcut = info.accelerator.parse().unwrap();
        assert_eq!(parsed, DEFAULT_SHORTCUT.parse::<Shortcut>().unwrap());
    }
}
