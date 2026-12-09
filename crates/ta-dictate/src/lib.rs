//! Dictation into other applications: injection policies, text
//! normalisation, injection history ("efface ça"), push-to-talk logic and OS
//! text injection (clipboard + paste, or typing).
//!
//! Everything except the [`inject`] OS backends is pure and tested without a
//! display. The Tauri integration (global shortcut, preview window, commands)
//! lives in `apps/desktop/src-tauri` and only glues these pieces together.
//!
//! ```
//! use ta_dictate::{DictationEvent, InjectionAction, InjectionMachine};
//!
//! let mut machine = InjectionMachine::default(); // policy: at the end
//! machine.handle(DictationEvent::Start);
//! machine.handle(DictationEvent::Cleaned { segment_id: 1, text: "ça marche.".into() });
//! assert_eq!(
//!     machine.handle(DictationEvent::End),
//!     vec![InjectionAction::Inject("Ça marche. ".into())]
//! );
//! // "efface ça" right after: as many Backspaces as injected characters.
//! assert_eq!(machine.handle(DictationEvent::Erase), vec![InjectionAction::Backspace(11)]);
//! ```

pub mod history;
pub mod inject;
pub mod normalize;
pub mod policy;
pub mod shortcut;

pub use history::{InjectionHistory, InjectionRecord, backspace_count};
#[cfg(feature = "os")]
pub use inject::{ClipboardInjector, TypingInjector, system_injector};
pub use inject::{InjectionMethod, Injector, InjectorOptions, RecordingInjector};
pub use normalize::{FrenchSpacing, NormalizeOptions, normalize};
pub use policy::{
    DictationEvent, InjectionAction, InjectionMachine, InjectionPolicy, MachineConfig,
};
pub use shortcut::{
    CANCEL_SHORTCUT, DEFAULT_SHORTCUT, DictationTrigger, KeyState, ShortcutMode, ShortcutTracker,
};

/// Errors of the OS injectors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The clipboard or the input simulation backend cannot be opened (no
    /// display, missing permission such as macOS Accessibility…).
    #[error("text injection unavailable: {0}")]
    Unavailable(String),
    #[error("clipboard error: {0}")]
    Clipboard(String),
    #[error("keyboard simulation error: {0}")]
    Input(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Everything the desktop app stores about dictation injection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct InjectionSettings {
    pub machine: MachineConfig,
    pub injector: InjectorOptions,
}
