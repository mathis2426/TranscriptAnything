//! Injection by synthetic key presses, one per character.

use std::time::Duration;

use super::keys::Keys;
use super::{Injector, InjectorOptions};
use crate::Result;

/// Types the text with synthetic key presses. On Windows each character is
/// sent as a Unicode key event (`KEYEVENTF_UNICODE`), independent of the
/// keyboard layout, so accents work on any layout. The clipboard is never
/// touched.
pub struct TypingInjector {
    keys: Keys,
    options: InjectorOptions,
}

impl TypingInjector {
    pub fn new(options: InjectorOptions) -> Result<Self> {
        Ok(Self {
            keys: Keys::new()?,
            options,
        })
    }

    fn prepare(&mut self) -> Result<()> {
        if self.options.release_modifiers {
            self.keys.release_modifiers()?;
        }
        Ok(())
    }
}

impl Injector for TypingInjector {
    fn inject(&mut self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.prepare()?;
        self.keys
            .type_text(text, Duration::from_millis(self.options.typing_delay_ms))
    }

    fn backspace(&mut self, count: usize) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        self.prepare()?;
        self.keys.backspace(
            count,
            Duration::from_millis(self.options.backspace_delay_ms),
        )
    }
}
