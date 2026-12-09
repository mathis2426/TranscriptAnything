//! Push-to-talk / toggle logic of the dictation shortcut, independent of the
//! global-shortcut backend (the Tauri plugin feeds raw press/release events).

use serde::{Deserialize, Serialize};

/// Default dictation shortcut, in the accelerator syntax of
/// `tauri-plugin-global-shortcut`.
///
/// Why `Ctrl+Shift+Space` (Windows first):
/// * comfortable to **hold** with one hand (push-to-talk);
/// * no Alt: on French and other AZERTY/QWERTZ layouts Ctrl+Alt is AltGr,
///   which types characters (`@`, `#`, `€`…);
/// * no Windows key: Win+Space switches the keyboard layout, Win+H starts
///   Windows voice typing;
/// * not Ctrl+Space (IME toggle on CJK systems, autocompletion in IDEs), not
///   Alt+Space (window system menu);
/// * known, minor conflicts, configurable: Word "non-breaking space", Excel
///   "select column", VS Code "parameter hints". The global shortcut takes
///   precedence while Transcript Anything runs.
pub const DEFAULT_SHORTCUT: &str = "Ctrl+Shift+Space";

/// How the shortcut drives a dictation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutMode {
    /// Dictate while the shortcut is held (default).
    #[default]
    PushToTalk,
    /// First press starts, second press stops.
    Toggle,
}

/// Raw state reported by the global shortcut backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyState {
    Pressed,
    Released,
}

/// What the application should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictationTrigger {
    Start,
    Stop,
    /// Escape during a dictation: stop and inject nothing.
    Cancel,
}

/// Key that cancels a running dictation. Only registered as a global
/// shortcut while a dictation runs, so it never steals Escape otherwise.
pub const CANCEL_SHORTCUT: &str = "Escape";

/// Turns raw press/release events into start/stop, ignoring key auto-repeat
/// (repeated `Pressed` while the key is held).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShortcutTracker {
    mode: ShortcutMode,
    key_down: bool,
    active: bool,
}

impl ShortcutTracker {
    pub fn new(mode: ShortcutMode) -> Self {
        Self {
            mode,
            key_down: false,
            active: false,
        }
    }

    pub fn mode(&self) -> ShortcutMode {
        self.mode
    }

    /// Whether a dictation is running.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Changes the mode. A running dictation is stopped (the returned trigger
    /// must be handled).
    pub fn set_mode(&mut self, mode: ShortcutMode) -> Option<DictationTrigger> {
        self.mode = mode;
        self.reset()
    }

    /// Forgets the key state (shortcut changed or unregistered). Returns
    /// `Stop` if a dictation was running.
    pub fn reset(&mut self) -> Option<DictationTrigger> {
        let was_active = self.active;
        self.key_down = false;
        self.active = false;
        was_active.then_some(DictationTrigger::Stop)
    }

    /// Escape pressed: cancels a running dictation. The dictation key may
    /// still be held (push-to-talk): its release is then ignored.
    pub fn cancel(&mut self) -> Option<DictationTrigger> {
        if !self.active {
            return None;
        }
        self.active = false;
        Some(DictationTrigger::Cancel)
    }

    pub fn on_key(&mut self, state: KeyState) -> Option<DictationTrigger> {
        match state {
            KeyState::Pressed => {
                if self.key_down {
                    return None; // auto-repeat
                }
                self.key_down = true;
                match self.mode {
                    ShortcutMode::PushToTalk => self.start(),
                    ShortcutMode::Toggle if self.active => self.stop(),
                    ShortcutMode::Toggle => self.start(),
                }
            }
            KeyState::Released => {
                if !self.key_down {
                    return None;
                }
                self.key_down = false;
                match self.mode {
                    ShortcutMode::PushToTalk => self.stop(),
                    ShortcutMode::Toggle => None,
                }
            }
        }
    }

    fn start(&mut self) -> Option<DictationTrigger> {
        if self.active {
            return None;
        }
        self.active = true;
        Some(DictationTrigger::Start)
    }

    fn stop(&mut self) -> Option<DictationTrigger> {
        if !self.active {
            return None;
        }
        self.active = false;
        Some(DictationTrigger::Stop)
    }
}

#[cfg(test)]
mod tests {
    use super::DictationTrigger::{Start, Stop};
    use super::KeyState::{Pressed, Released};
    use super::*;

    #[test]
    fn push_to_talk_starts_on_press_and_stops_on_release() {
        let mut t = ShortcutTracker::new(ShortcutMode::PushToTalk);
        assert_eq!(t.on_key(Pressed), Some(Start));
        assert!(t.is_active());
        // Auto-repeat while held.
        assert_eq!(t.on_key(Pressed), None);
        assert_eq!(t.on_key(Pressed), None);
        assert_eq!(t.on_key(Released), Some(Stop));
        assert!(!t.is_active());
        // Stray release.
        assert_eq!(t.on_key(Released), None);
    }

    #[test]
    fn toggle_flips_on_each_press() {
        let mut t = ShortcutTracker::new(ShortcutMode::Toggle);
        assert_eq!(t.on_key(Pressed), Some(Start));
        assert_eq!(t.on_key(Pressed), None, "auto-repeat");
        assert_eq!(t.on_key(Released), None);
        assert!(t.is_active());
        assert_eq!(t.on_key(Pressed), Some(Stop));
        assert_eq!(t.on_key(Released), None);
        assert_eq!(t.on_key(Pressed), Some(Start));
    }

    #[test]
    fn reset_and_mode_change_stop_a_running_dictation() {
        let mut t = ShortcutTracker::new(ShortcutMode::Toggle);
        assert_eq!(t.reset(), None);
        t.on_key(Pressed);
        assert_eq!(t.set_mode(ShortcutMode::PushToTalk), Some(Stop));
        assert_eq!(t.mode(), ShortcutMode::PushToTalk);
        // The key is considered up: the next press starts again.
        assert_eq!(t.on_key(Pressed), Some(Start));
        assert_eq!(t.reset(), Some(Stop));
    }

    #[test]
    fn escape_cancels_and_the_release_is_ignored() {
        let mut t = ShortcutTracker::new(ShortcutMode::PushToTalk);
        assert_eq!(t.cancel(), None, "nothing to cancel");
        assert_eq!(t.on_key(Pressed), Some(Start));
        assert_eq!(t.cancel(), Some(DictationTrigger::Cancel));
        assert!(!t.is_active());
        assert_eq!(t.cancel(), None);
        // Releasing the held shortcut after Escape does not stop again.
        assert_eq!(t.on_key(Released), None);
        assert_eq!(t.on_key(Pressed), Some(Start));
        assert_eq!(t.on_key(Released), Some(Stop));

        let mut t = ShortcutTracker::new(ShortcutMode::Toggle);
        t.on_key(Pressed);
        t.on_key(Released);
        assert_eq!(t.cancel(), Some(DictationTrigger::Cancel));
        // The next press starts a new dictation.
        assert_eq!(t.on_key(Pressed), Some(Start));
    }

    #[test]
    fn default_is_push_to_talk() {
        assert_eq!(ShortcutMode::default(), ShortcutMode::PushToTalk);
        assert_eq!(
            serde_json::to_string(&ShortcutMode::PushToTalk).unwrap(),
            r#""push_to_talk""#
        );
    }
}
