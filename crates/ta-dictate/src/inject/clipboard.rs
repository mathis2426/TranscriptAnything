//! Injection through the clipboard: save, fill, paste, restore.

use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use arboard::{Clipboard, ImageData};

use super::keys::Keys;
use super::{Injector, InjectorOptions};
use crate::{Error, Result};

fn clipboard_error(e: arboard::Error) -> Error {
    Error::Clipboard(e.to_string())
}

/// What the clipboard held before an injection.
///
/// Only one representation is kept, in this order of preference: file list,
/// HTML (with its plain-text alternative), plain text, image. Anything else
/// is **not restorable** and the clipboard is left empty after the paste:
/// application-specific formats (an Excel range keeps its HTML/text forms but
/// loses its native format, RTF is dropped in favour of HTML), several formats
/// at once, or a format `arboard` cannot read.
#[derive(Debug, Clone)]
pub enum ClipboardSnapshot {
    /// Empty, or in a format that cannot be read back.
    Empty,
    Text(String),
    Html {
        html: String,
        alt_text: Option<String>,
    },
    Files(Vec<PathBuf>),
    Image(ImageData<'static>),
}

impl ClipboardSnapshot {
    pub fn capture(clipboard: &mut Clipboard) -> ClipboardSnapshot {
        if let Ok(files) = clipboard.get().file_list()
            && !files.is_empty()
        {
            return ClipboardSnapshot::Files(files);
        }
        if let Ok(html) = clipboard.get().html()
            && !html.is_empty()
        {
            return ClipboardSnapshot::Html {
                html,
                alt_text: clipboard.get_text().ok(),
            };
        }
        if let Ok(text) = clipboard.get_text() {
            return ClipboardSnapshot::Text(text);
        }
        if let Ok(image) = clipboard.get_image() {
            return ClipboardSnapshot::Image(image);
        }
        ClipboardSnapshot::Empty
    }

    pub fn restore(self, clipboard: &mut Clipboard, exclude_from_history: bool) -> Result<()> {
        match self {
            ClipboardSnapshot::Empty => clipboard.clear(),
            ClipboardSnapshot::Text(text) => set(clipboard, exclude_from_history).text(text),
            ClipboardSnapshot::Html { html, alt_text } => {
                set(clipboard, exclude_from_history).html(html, alt_text)
            }
            ClipboardSnapshot::Files(files) => {
                set(clipboard, exclude_from_history).file_list(&files)
            }
            ClipboardSnapshot::Image(image) => set(clipboard, exclude_from_history).image(image),
        }
        .map_err(clipboard_error)
    }
}

/// A `set` operation, flagged so that clipboard history and cloud sync skip
/// it when asked.
fn set(clipboard: &mut Clipboard, exclude_from_history: bool) -> arboard::Set<'_> {
    let op = clipboard.set();
    if !exclude_from_history {
        return op;
    }
    #[cfg(target_os = "windows")]
    let op = {
        use arboard::SetExtWindows;
        op.exclude_from_history().exclude_from_cloud()
    };
    #[cfg(target_os = "macos")]
    let op = {
        use arboard::SetExtApple;
        op.exclude_from_history()
    };
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "android", target_os = "emscripten"))
    ))]
    let op = {
        use arboard::SetExtLinux;
        op.exclude_from_history()
    };
    op
}

/// Default injector: clipboard + Ctrl+V (Cmd+V on macOS), with the previous
/// clipboard content saved and restored.
///
/// Sequence: snapshot → set text → wait `paste_delay_ms` → paste shortcut →
/// wait `restore_delay_ms` → restore, **only if the clipboard still holds our
/// text** (if the user copied something meanwhile, it is kept).
pub struct ClipboardInjector {
    clipboard: Clipboard,
    keys: Keys,
    options: InjectorOptions,
}

impl ClipboardInjector {
    pub fn new(options: InjectorOptions) -> Result<Self> {
        let clipboard = Clipboard::new().map_err(|e| Error::Unavailable(e.to_string()))?;
        Ok(Self {
            clipboard,
            keys: Keys::new()?,
            options,
        })
    }

    fn release_modifiers(&mut self) -> Result<()> {
        if self.options.release_modifiers {
            self.keys.release_modifiers()?;
        }
        Ok(())
    }
}

impl Injector for ClipboardInjector {
    fn inject(&mut self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let exclude = self.options.exclude_from_history;
        let snapshot = self
            .options
            .restore_clipboard
            .then(|| ClipboardSnapshot::capture(&mut self.clipboard));
        set(&mut self.clipboard, exclude)
            .text(text)
            .map_err(clipboard_error)?;
        sleep(Duration::from_millis(self.options.paste_delay_ms));
        let pasted = self.release_modifiers().and_then(|()| self.keys.paste());
        if let Some(snapshot) = snapshot {
            sleep(Duration::from_millis(self.options.restore_delay_ms));
            let still_ours = self.clipboard.get_text().is_ok_and(|t| t == text);
            if still_ours {
                snapshot.restore(&mut self.clipboard, exclude)?;
            }
        }
        pasted
    }

    fn backspace(&mut self, count: usize) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        self.release_modifiers()?;
        self.keys.backspace(
            count,
            Duration::from_millis(self.options.backspace_delay_ms),
        )
    }
}
