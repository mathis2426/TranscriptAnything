//! Memory of the last injection, for "efface ça / scratch that" once the text
//! has left the application.

/// Number of keystrokes needed to delete `text` with Backspace: one per Unicode
/// scalar value (`\r\n` counts as one, like in editors).
///
/// Most editors delete one scalar value per Backspace. Exceptions (an emoji
/// made of several code points, a letter followed by a combining accent) are
/// rare in recognised speech; see the crate README for the limits.
pub fn backspace_count(text: &str) -> usize {
    text.chars().count() - text.matches("\r\n").count()
}

/// Where the cursor stands after an injection, to choose spacing and
/// capitalisation of the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorContext {
    /// The next text must start with a space (previous text ended with a word
    /// or punctuation, not with whitespace).
    pub needs_separator: bool,
    /// The next text starts a sentence.
    pub starts_sentence: bool,
}

impl CursorContext {
    /// Context at the start of a dictation: unknown cursor, assumed to be at
    /// the beginning of a sentence with nothing to separate from.
    pub const FRESH: CursorContext = CursorContext {
        needs_separator: false,
        starts_sentence: true,
    };

    /// Context after `text` was typed in this context.
    pub fn after(self, text: &str) -> CursorContext {
        if text.is_empty() {
            return self;
        }
        CursorContext {
            needs_separator: !text.ends_with(char::is_whitespace),
            starts_sentence: crate::normalize::ends_sentence(text),
        }
    }
}

/// One injected chunk of text, as it was sent to the target application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectionRecord {
    /// Exact text sent (separator included).
    pub text: String,
    /// Cursor context before the injection, restored when it is erased.
    pub before: CursorContext,
}

impl InjectionRecord {
    pub fn backspaces(&self) -> usize {
        backspace_count(&self.text)
    }
}

/// Keeps the last injection only: "efface ça" can go back one injection, not
/// further (the text outside the app may have been edited by the user).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InjectionHistory {
    last: Option<InjectionRecord>,
}

impl InjectionHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a new injection; it replaces the previous one.
    pub fn record(&mut self, record: InjectionRecord) {
        self.last = Some(record);
    }

    /// Extends the last injection (live typing appends to the same sentence).
    pub fn last_mut(&mut self) -> Option<&mut InjectionRecord> {
        self.last.as_mut()
    }

    pub fn last(&self) -> Option<&InjectionRecord> {
        self.last.as_ref()
    }

    /// Length in characters of the last injection (0 when there is none).
    pub fn last_len(&self) -> usize {
        self.last.as_ref().map_or(0, InjectionRecord::backspaces)
    }

    /// Removes and returns the last injection, to erase it.
    pub fn take_last(&mut self) -> Option<InjectionRecord> {
        self.last.take()
    }

    /// Forgets everything (e.g. focus moved to another application).
    pub fn clear(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_characters_not_bytes() {
        assert_eq!(backspace_count("déjà"), 4);
        assert_eq!(backspace_count("Ça marche\u{a0}: ok"), 14);
        assert_eq!(backspace_count("a\r\nb"), 3);
        assert_eq!(backspace_count(""), 0);
    }

    #[test]
    fn keeps_only_the_last_injection() {
        let mut h = InjectionHistory::new();
        assert_eq!(h.last_len(), 0);
        h.record(InjectionRecord {
            text: "Bonjour.".into(),
            before: CursorContext::FRESH,
        });
        h.record(InjectionRecord {
            text: " Ça va ?".into(),
            before: CursorContext::FRESH,
        });
        assert_eq!(h.last_len(), 8);
        assert_eq!(h.take_last().unwrap().text, " Ça va ?");
        assert!(h.take_last().is_none(), "capped to the last injection");
    }

    #[test]
    fn cursor_context_follows_text() {
        let c = CursorContext::FRESH.after("Bonjour Paul");
        assert!(c.needs_separator && !c.starts_sentence);
        let c = c.after(" ça va ?");
        assert!(c.needs_separator && c.starts_sentence);
        let c = c.after("Fin. ");
        assert!(!c.needs_separator && c.starts_sentence);
        assert_eq!(c.after(""), c);
    }
}
