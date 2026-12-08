//! Text injection into the focused application.
//!
//! [`Injector`] executes [`InjectionAction`]s. Two OS implementations exist
//! behind the `os` feature:
//! * [`ClipboardInjector`] (default): saves the clipboard, puts the text in it,
//!   sends Ctrl+V (Cmd+V on macOS), then restores the clipboard;
//! * [`TypingInjector`]: types the text character by character, for fields
//!   where pasting is blocked.
//!
//! [`RecordingInjector`] simulates a text field, for tests.

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::policy::InjectionAction;

#[cfg(feature = "os")]
mod clipboard;
#[cfg(feature = "os")]
mod keys;
#[cfg(feature = "os")]
mod typing;

#[cfg(feature = "os")]
pub use clipboard::{ClipboardInjector, ClipboardSnapshot};
#[cfg(feature = "os")]
pub use typing::TypingInjector;

/// Executes injection actions in the application that has the focus.
pub trait Injector {
    /// Inserts `text` at the cursor.
    fn inject(&mut self, text: &str) -> Result<()>;

    /// Presses Backspace `count` times.
    fn backspace(&mut self, count: usize) -> Result<()>;

    /// Executes actions in order, stopping at the first error.
    fn apply(&mut self, actions: &[InjectionAction]) -> Result<()> {
        for action in actions {
            match action {
                InjectionAction::Inject(text) => self.inject(text)?,
                InjectionAction::Backspace(count) => self.backspace(*count)?,
            }
        }
        Ok(())
    }
}

impl<I: Injector + ?Sized> Injector for Box<I> {
    fn inject(&mut self, text: &str) -> Result<()> {
        (**self).inject(text)
    }

    fn backspace(&mut self, count: usize) -> Result<()> {
        (**self).backspace(count)
    }
}

/// How text reaches the target application.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InjectionMethod {
    /// Clipboard + paste shortcut, clipboard restored afterwards (default:
    /// fast, reliable with accents and long text).
    #[default]
    Clipboard,
    /// Synthetic key presses, one per character (fields that block pasting,
    /// remote desktops). Slower; never touches the clipboard.
    Typing,
}

/// Options of the OS injectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InjectorOptions {
    pub method: InjectionMethod,
    /// Clipboard: put the previous clipboard content back after pasting.
    pub restore_clipboard: bool,
    /// Clipboard: delay between the paste shortcut and the restoration, in
    /// ms. Applications read the clipboard asynchronously: too short and they
    /// paste the restored content instead of the dictation.
    pub restore_delay_ms: u64,
    /// Clipboard: delay between filling the clipboard and the paste shortcut,
    /// in ms.
    pub paste_delay_ms: u64,
    /// Keep dictated text out of clipboard history and cloud sync (Windows
    /// Win+V history, macOS/Linux clipboard managers that honour the hint).
    pub exclude_from_history: bool,
    /// Release Ctrl and Shift (and Cmd on macOS) before injecting, in case the
    /// push-to-talk shortcut is still physically held: otherwise Ctrl+V would
    /// become Ctrl+Shift+V and typed letters would turn into shortcuts.
    pub release_modifiers: bool,
    /// Delay between two Backspace presses, in ms.
    pub backspace_delay_ms: u64,
    /// Typing: delay between two characters, in ms (0 = send the whole text
    /// at once, fastest).
    pub typing_delay_ms: u64,
}

impl Default for InjectorOptions {
    fn default() -> Self {
        Self {
            method: InjectionMethod::Clipboard,
            restore_clipboard: true,
            restore_delay_ms: 300,
            paste_delay_ms: 30,
            exclude_from_history: true,
            release_modifiers: true,
            backspace_delay_ms: 2,
            typing_delay_ms: 0,
        }
    }
}

/// The OS injector selected by `options.method`.
///
/// Create it on the thread that uses it, right before injecting: on macOS and
/// Linux the underlying handles are not `Send`, and on Windows the clipboard
/// is only opened during each operation anyway.
#[cfg(feature = "os")]
pub fn system_injector(options: &InjectorOptions) -> Result<Box<dyn Injector>> {
    Ok(match options.method {
        InjectionMethod::Clipboard => Box::new(ClipboardInjector::new(*options)?),
        InjectionMethod::Typing => Box::new(TypingInjector::new(*options)?),
    })
}

/// A fake text field: applies actions to [`text`](Self::text) and records
/// them. No OS access.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordingInjector {
    pub text: String,
    pub actions: Vec<InjectionAction>,
}

impl Injector for RecordingInjector {
    fn inject(&mut self, text: &str) -> Result<()> {
        self.text.push_str(text);
        self.actions.push(InjectionAction::Inject(text.to_string()));
        Ok(())
    }

    fn backspace(&mut self, count: usize) -> Result<()> {
        for _ in 0..count {
            self.text.pop();
        }
        self.actions.push(InjectionAction::Backspace(count));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_injector_simulates_a_field() {
        let mut f = RecordingInjector::default();
        f.apply(&[
            InjectionAction::Inject("Ça marche".into()),
            InjectionAction::Backspace(6),
            InjectionAction::Inject("va".into()),
        ])
        .unwrap();
        assert_eq!(f.text, "Ça va");
        assert_eq!(f.actions.len(), 3);
        // Through a trait object too.
        let mut boxed: Box<dyn Injector> = Box::new(RecordingInjector::default());
        boxed.inject("x").unwrap();
    }

    #[test]
    fn options_json() {
        let o: InjectorOptions = serde_json::from_str(r#"{"method":"typing"}"#).unwrap();
        assert_eq!(o.method, InjectionMethod::Typing);
        assert!(o.restore_clipboard && o.release_modifiers);
        assert_eq!(o.restore_delay_ms, 300);
    }
}
