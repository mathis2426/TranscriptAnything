//! Synthetic keyboard input through `enigo`, shared by both injectors.

use std::thread::sleep;
use std::time::Duration;

use enigo::{Direction, Enigo, Key, Keyboard, Settings};

use crate::{Error, Result};

/// Modifier that triggers the paste shortcut.
#[cfg(target_os = "macos")]
const PASTE_MODIFIER: Key = Key::Meta;
#[cfg(not(target_os = "macos"))]
const PASTE_MODIFIER: Key = Key::Control;

/// The `V` key. On Windows the virtual-key code is layout independent
/// (AZERTY, QWERTZ…), which is what applications check for Ctrl+V.
#[cfg(target_os = "windows")]
const V_KEY: Key = Key::V;
#[cfg(not(target_os = "windows"))]
const V_KEY: Key = Key::Unicode('v');

/// Modifiers released before injecting. Alt and the Windows key are left
/// alone: a lone key-up can open a menu or the Start menu.
#[cfg(target_os = "macos")]
const RELEASED_MODIFIERS: &[Key] = &[Key::Shift, Key::Control, Key::Meta];
#[cfg(not(target_os = "macos"))]
const RELEASED_MODIFIERS: &[Key] = &[Key::Shift, Key::Control];

fn input_error(e: enigo::InputError) -> Error {
    Error::Input(e.to_string())
}

pub(crate) struct Keys {
    enigo: Enigo,
}

impl Keys {
    pub(crate) fn new() -> Result<Self> {
        let settings = Settings {
            // We never leave keys held on purpose; if we panic mid-shortcut,
            // release them.
            release_keys_when_dropped: true,
            ..Settings::default()
        };
        let enigo = Enigo::new(&settings).map_err(|e| Error::Unavailable(e.to_string()))?;
        Ok(Self { enigo })
    }

    pub(crate) fn release_modifiers(&mut self) -> Result<()> {
        for key in RELEASED_MODIFIERS {
            self.enigo
                .key(*key, Direction::Release)
                .map_err(input_error)?;
        }
        Ok(())
    }

    /// Ctrl+V (Cmd+V on macOS).
    pub(crate) fn paste(&mut self) -> Result<()> {
        self.enigo
            .key(PASTE_MODIFIER, Direction::Press)
            .map_err(input_error)?;
        let clicked = self.enigo.key(V_KEY, Direction::Click);
        // Always release the modifier, even if V failed.
        let released = self.enigo.key(PASTE_MODIFIER, Direction::Release);
        clicked.map_err(input_error)?;
        released.map_err(input_error)
    }

    pub(crate) fn backspace(&mut self, count: usize, delay: Duration) -> Result<()> {
        for i in 0..count {
            if i > 0 && !delay.is_zero() {
                sleep(delay);
            }
            self.enigo
                .key(Key::Backspace, Direction::Click)
                .map_err(input_error)?;
        }
        Ok(())
    }

    /// Types `text`; line breaks are sent as Enter.
    pub(crate) fn type_text(&mut self, text: &str, delay: Duration) -> Result<()> {
        let text = text.replace("\r\n", "\n");
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.enigo
                    .key(Key::Return, Direction::Click)
                    .map_err(input_error)?;
            }
            if delay.is_zero() {
                self.enigo.text(line).map_err(input_error)?;
            } else {
                let mut buf = [0u8; 4];
                for c in line.chars() {
                    self.enigo
                        .text(c.encode_utf8(&mut buf))
                        .map_err(input_error)?;
                    sleep(delay);
                }
            }
        }
        Ok(())
    }
}
