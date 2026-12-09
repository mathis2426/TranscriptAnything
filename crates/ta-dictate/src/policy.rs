//! Injection policies (doc 06, §2.5) as a pure state machine.
//!
//! [`InjectionMachine`] receives [`DictationEvent`]s (segments from the live
//! pipeline, end of dictation, "efface ça") and answers with the
//! [`InjectionAction`]s to perform in the target application. It never touches
//! the OS: an [`Injector`](crate::Injector) executes the actions.
//!
//! Once injected, text is considered **non revisable** (it lives in another
//! application). The only ways back are the live-typing corrections, limited to
//! the current sentence, and "efface ça" right after an injection.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use ta_core::transcript::{Segment, SegmentState, join_words};

use crate::history::{CursorContext, InjectionHistory, InjectionRecord, backspace_count};
use crate::normalize::{NormalizeOptions, normalize};

/// When dictated text is sent to the target application.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InjectionPolicy {
    /// Default: the cleaned text is injected once, when the dictation ends
    /// (shortcut released).
    #[default]
    AtEnd,
    /// Each utterance is injected once final and cleaned.
    PerSentence,
    /// Experimental, off by default: the stable prefix is typed while
    /// speaking; corrections use Backspace, limited to the current sentence.
    /// Must not be used in terminals, with an active IME or in fields with
    /// autocompletion.
    LiveTyping,
}

/// Configuration of [`InjectionMachine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MachineConfig {
    pub policy: InjectionPolicy,
    pub normalize: NormalizeOptions,
    /// `PerSentence`: wait for the cleaned text (pass 3) before injecting an
    /// utterance. Set to `false` when cleaning is disabled ("Brut" mode): the
    /// final text (pass 2) is injected as soon as it arrives.
    pub wait_for_cleaned: bool,
    /// Append a space after each finished injection, so that two dictations
    /// in a row are separated ("Bonjour. " + "Ça va ? "). Not added after a
    /// line break. A trailing space is invisible in most fields, a missing
    /// one is not.
    pub trailing_space: bool,
}

impl Default for MachineConfig {
    fn default() -> Self {
        Self {
            policy: InjectionPolicy::AtEnd,
            normalize: NormalizeOptions::default(),
            wait_for_cleaned: true,
            trailing_space: true,
        }
    }
}

/// Input of the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DictationEvent {
    /// A dictation starts (shortcut pressed). Resets the per-dictation state;
    /// the history of the previous dictation stays erasable.
    Start,
    /// Pass 1 revision: `stable` is the stable prefix of the segment (words
    /// that will not change any more). Used by `LiveTyping` only.
    Partial { segment_id: u64, stable: String },
    /// Pass 2: final verbatim of the utterance.
    Final { segment_id: u64, text: String },
    /// Pass 3: cleaned text of the utterance (may be empty if everything was
    /// deleted, e.g. the utterance only held a voice command).
    Cleaned { segment_id: u64, text: String },
    /// The dictation ends (shortcut released and pipeline flushed). Send it
    /// after the last `Cleaned` you want to wait for.
    End,
    /// "efface ça / scratch that". Before injection it removes the latest
    /// buffered utterance; after injection it deletes the last injection with
    /// Backspace. Send it *before* the text of the utterance that holds the
    /// command (command words removed), never with the command as text.
    Erase,
    /// Cancels the last `Erase` (re-injects the erased text, or puts the
    /// utterance back in the buffer).
    UndoErase,
    /// Abandons the dictation (Escape): buffered text is dropped, nothing
    /// more is injected. Revisions and `End` arriving afterwards for this
    /// dictation are ignored until the next `Start`. Text already injected
    /// (`PerSentence`, `LiveTyping`) stays and remains erasable.
    Cancel,
}

impl DictationEvent {
    /// The event matching a revision of a live segment from the pipeline.
    pub fn from_segment(segment: &Segment) -> DictationEvent {
        let segment_id = segment.id;
        match segment.state {
            SegmentState::Provisional => {
                let stable = segment.stable_len.min(segment.words.len());
                DictationEvent::Partial {
                    segment_id,
                    stable: join_words(segment.words[..stable].iter().map(|w| w.text.as_str())),
                }
            }
            SegmentState::Final => DictationEvent::Final {
                segment_id,
                text: segment.verbatim(),
            },
            SegmentState::Cleaned | SegmentState::Sealed => DictationEvent::Cleaned {
                segment_id,
                text: segment.clean(),
            },
        }
    }
}

/// Output of the machine: what to do in the target application. An event that
/// requires nothing ("noop") yields an empty list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum InjectionAction {
    /// Insert this exact text at the cursor.
    Inject(String),
    /// Press Backspace this many times.
    Backspace(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Pending {
    text: String,
    cleaned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LiveSegment {
    id: u64,
    before: CursorContext,
    typed: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Erased {
    /// An utterance removed from the buffer before injection.
    Buffered { id: u64, pending: Pending },
    /// An injection deleted with Backspace.
    Injected(InjectionRecord),
}

/// Pure state machine implementing the injection policies.
#[derive(Debug, Clone)]
pub struct InjectionMachine {
    config: MachineConfig,
    /// Utterances of the current dictation not injected yet, by segment id.
    pending: BTreeMap<u64, Pending>,
    /// Segments already injected or dropped: later events about them are
    /// ignored (injected text is not revisable).
    finished: BTreeSet<u64>,
    /// Cursor context for the next injection.
    context: CursorContext,
    /// `LiveTyping`: the sentence being typed.
    live: Option<LiveSegment>,
    history: InjectionHistory,
    erased: Option<Erased>,
    /// The current dictation was cancelled (Escape): its late revisions and
    /// its `End` inject nothing, until the next `Start`.
    cancelled: bool,
}

impl Default for InjectionMachine {
    fn default() -> Self {
        Self::new(MachineConfig::default())
    }
}

impl InjectionMachine {
    pub fn new(config: MachineConfig) -> Self {
        Self {
            config,
            pending: BTreeMap::new(),
            finished: BTreeSet::new(),
            context: CursorContext::FRESH,
            live: None,
            history: InjectionHistory::new(),
            erased: None,
            cancelled: false,
        }
    }

    pub fn config(&self) -> &MachineConfig {
        &self.config
    }

    /// Changes the configuration; buffered text and history are kept.
    pub fn set_config(&mut self, config: MachineConfig) {
        self.config = config;
    }

    pub fn history(&self) -> &InjectionHistory {
        &self.history
    }

    /// Text buffered and not injected yet, in order (for the preview window).
    pub fn pending_text(&self) -> String {
        self.pending
            .values()
            .map(|p| p.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Feeds one event and returns the actions to perform, in order.
    pub fn handle(&mut self, event: DictationEvent) -> Vec<InjectionAction> {
        let policy = self.config.policy;
        if self.cancelled
            && matches!(
                event,
                DictationEvent::Partial { .. }
                    | DictationEvent::Final { .. }
                    | DictationEvent::Cleaned { .. }
                    | DictationEvent::End
            )
        {
            // Text of a cancelled dictation still flowing out of the
            // pipeline: dropped.
            return Vec::new();
        }
        match event {
            DictationEvent::Start => {
                self.cancelled = false;
                self.end_dictation();
                self.finished.clear();
                self.context = CursorContext::FRESH;
                Vec::new()
            }
            DictationEvent::Partial { segment_id, stable } => match policy {
                InjectionPolicy::LiveTyping => self.live_update(segment_id, &stable, false),
                _ => Vec::new(),
            },
            DictationEvent::Final { segment_id, text } => match policy {
                InjectionPolicy::LiveTyping => self.live_update(segment_id, &text, true),
                InjectionPolicy::AtEnd => {
                    self.buffer(segment_id, text, false);
                    Vec::new()
                }
                InjectionPolicy::PerSentence => {
                    self.buffer(segment_id, text, false);
                    self.flush_ready(false)
                }
            },
            DictationEvent::Cleaned { segment_id, text } => match policy {
                InjectionPolicy::LiveTyping => self.live_update(segment_id, &text, true),
                InjectionPolicy::AtEnd => {
                    self.buffer(segment_id, text, true);
                    Vec::new()
                }
                InjectionPolicy::PerSentence => {
                    self.buffer(segment_id, text, true);
                    self.flush_ready(false)
                }
            },
            DictationEvent::End => {
                let actions = match policy {
                    InjectionPolicy::AtEnd => self.flush_joined(),
                    // Also flushes leftovers if the policy changed mid-dictation.
                    InjectionPolicy::PerSentence | InjectionPolicy::LiveTyping => {
                        self.flush_ready(true)
                    }
                };
                self.end_dictation();
                actions
            }
            DictationEvent::Erase => self.erase(),
            DictationEvent::UndoErase => self.undo_erase(),
            DictationEvent::Cancel => {
                let ids: Vec<u64> = self.pending.keys().copied().collect();
                self.finished.extend(ids);
                self.pending.clear();
                self.end_dictation();
                self.cancelled = true;
                Vec::new()
            }
        }
    }

    /// Feeds several events and concatenates the actions.
    pub fn handle_all(
        &mut self,
        events: impl IntoIterator<Item = DictationEvent>,
    ) -> Vec<InjectionAction> {
        events.into_iter().flat_map(|e| self.handle(e)).collect()
    }

    /// Clears per-dictation state that cannot outlive the dictation.
    fn end_dictation(&mut self) {
        self.finish_live();
        if matches!(self.erased, Some(Erased::Buffered { .. })) {
            self.erased = None;
        }
    }

    fn finish_live(&mut self) {
        if let Some(live) = self.live.take() {
            self.finished.insert(live.id);
        }
    }

    fn buffer(&mut self, id: u64, text: String, cleaned: bool) {
        if self.finished.contains(&id) {
            return;
        }
        let entry = self.pending.entry(id).or_insert(Pending {
            text: String::new(),
            cleaned: false,
        });
        // A late final must not override the cleaned text.
        if entry.cleaned && !cleaned {
            return;
        }
        *entry = Pending { text, cleaned };
    }

    /// Text to inject for `text` in `context`: normalised, with a leading
    /// separator if needed and, for finished text, the trailing space.
    fn compose(&self, text: &str, context: CursorContext, finished: bool) -> String {
        let normalized = normalize(text, &self.config.normalize, context.starts_sentence);
        if normalized.is_empty() {
            return normalized;
        }
        let mut out = String::with_capacity(normalized.len() + 2);
        if context.needs_separator && !normalized.starts_with([',', '.', '…', ')', ']', '\n']) {
            out.push(' ');
        }
        out.push_str(&normalized);
        if finished && self.config.trailing_space && !out.ends_with(char::is_whitespace) {
            out.push(' ');
        }
        out
    }

    /// Records and returns an injection of `text` (already composed).
    fn inject(&mut self, text: String) -> Vec<InjectionAction> {
        if text.is_empty() {
            return Vec::new();
        }
        self.history.record(InjectionRecord {
            text: text.clone(),
            before: self.context,
        });
        self.context = self.context.after(&text);
        self.erased = None;
        vec![InjectionAction::Inject(text)]
    }

    /// `PerSentence`: injects buffered utterances from the oldest, as long as
    /// they are ready (or all of them when `force`), keeping their order.
    fn flush_ready(&mut self, force: bool) -> Vec<InjectionAction> {
        let mut actions = Vec::new();
        while let Some(entry) = self.pending.first_entry() {
            let p = entry.get();
            let ready = force || p.cleaned || !self.config.wait_for_cleaned;
            if !ready {
                break;
            }
            let (id, p) = entry.remove_entry();
            self.finished.insert(id);
            let text = self.compose(&p.text, self.context, true);
            actions.extend(self.inject(text));
        }
        actions
    }

    /// `AtEnd`: one injection with every buffered utterance.
    fn flush_joined(&mut self) -> Vec<InjectionAction> {
        let joined = self.pending_text();
        let ids: Vec<u64> = self.pending.keys().copied().collect();
        self.finished.extend(ids);
        self.pending.clear();
        let text = self.compose(&joined, self.context, true);
        self.inject(text)
    }

    /// `LiveTyping`: brings the typed text of segment `id` to `text`.
    fn live_update(&mut self, id: u64, text: &str, finished: bool) -> Vec<InjectionAction> {
        if self.finished.contains(&id) {
            return Vec::new();
        }
        if let Some(live) = &self.live {
            if id < live.id {
                // Late event about an older sentence: not revisable any more.
                return Vec::new();
            }
            if id > live.id {
                // A new sentence starts: the previous one is frozen.
                self.finish_live();
            }
        }
        let context = self.context;
        let mut live = self.live.take().unwrap_or(LiveSegment {
            id,
            before: context,
            typed: String::new(),
        });
        let target = self.compose(text, live.before, finished);
        let actions = diff_actions(&live.typed, &target);
        live.typed = target;
        if !actions.is_empty() {
            self.history.record(InjectionRecord {
                text: live.typed.clone(),
                before: live.before,
            });
            self.context = live.before.after(&live.typed);
            self.erased = None;
        }
        self.live = Some(live);
        actions
    }

    fn erase(&mut self) -> Vec<InjectionAction> {
        // Before injection: edit the buffer (latest non-empty utterance).
        let last_buffered = self
            .pending
            .iter()
            .rev()
            .find(|(_, p)| !p.text.trim().is_empty())
            .map(|(&id, _)| id);
        if let Some(id) = last_buffered {
            let pending = self.pending.remove(&id).expect("id comes from the map");
            self.finished.insert(id);
            self.erased = Some(Erased::Buffered { id, pending });
            return Vec::new();
        }
        // After injection: delete the last injection, and only that one.
        self.finish_live();
        match self.history.take_last() {
            Some(record) => {
                let count = record.backspaces();
                self.context = record.before;
                self.erased = Some(Erased::Injected(record));
                if count == 0 {
                    Vec::new()
                } else {
                    vec![InjectionAction::Backspace(count)]
                }
            }
            None => Vec::new(),
        }
    }

    fn undo_erase(&mut self) -> Vec<InjectionAction> {
        match self.erased.take() {
            Some(Erased::Buffered { id, pending }) => {
                self.finished.remove(&id);
                self.pending.insert(id, pending);
                if self.config.policy == InjectionPolicy::PerSentence {
                    self.flush_ready(false)
                } else {
                    Vec::new()
                }
            }
            Some(Erased::Injected(record)) => {
                let text = record.text.clone();
                self.context = record.before.after(&text);
                self.history.record(record);
                vec![InjectionAction::Inject(text)]
            }
            None => Vec::new(),
        }
    }
}

/// Backspaces and insertion turning `typed` into `target`.
fn diff_actions(typed: &str, target: &str) -> Vec<InjectionAction> {
    let common_bytes: usize = typed
        .chars()
        .zip(target.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let to_delete = backspace_count(&typed[common_bytes..]);
    let to_insert = &target[common_bytes..];
    let mut actions = Vec::new();
    if to_delete > 0 {
        actions.push(InjectionAction::Backspace(to_delete));
    }
    if !to_insert.is_empty() {
        actions.push(InjectionAction::Inject(to_insert.to_string()));
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inject::{Injector, RecordingInjector};
    use crate::normalize::FrenchSpacing;
    use DictationEvent as E;
    use InjectionAction::{Backspace, Inject};

    fn machine(policy: InjectionPolicy) -> InjectionMachine {
        InjectionMachine::new(MachineConfig {
            policy,
            ..Default::default()
        })
    }

    fn fin(id: u64, text: &str) -> DictationEvent {
        E::Final {
            segment_id: id,
            text: text.into(),
        }
    }

    fn clean(id: u64, text: &str) -> DictationEvent {
        E::Cleaned {
            segment_id: id,
            text: text.into(),
        }
    }

    fn partial(id: u64, stable: &str) -> DictationEvent {
        E::Partial {
            segment_id: id,
            stable: stable.into(),
        }
    }

    fn inject(text: &str) -> InjectionAction {
        Inject(text.into())
    }

    /// Runs the events through a simulated text field and returns its content.
    fn field(m: &mut InjectionMachine, events: Vec<DictationEvent>) -> String {
        let mut field = RecordingInjector::default();
        for e in events {
            field.apply(&m.handle(e)).unwrap();
        }
        field.text
    }

    // ---- AtEnd ----------------------------------------------------------

    #[test]
    fn at_end_is_the_default_policy() {
        assert_eq!(MachineConfig::default().policy, InjectionPolicy::AtEnd);
        assert_eq!(InjectionPolicy::default(), InjectionPolicy::AtEnd);
    }

    #[test]
    fn at_end_injects_nothing_before_end() {
        let mut m = machine(InjectionPolicy::AtEnd);
        assert!(m.handle(E::Start).is_empty());
        assert!(m.handle(partial(1, "bonjour")).is_empty());
        assert!(m.handle(fin(1, "bonjour Paul.")).is_empty());
        assert!(m.handle(clean(1, "Bonjour Paul.")).is_empty());
        assert!(m.handle(fin(2, "ça va ?")).is_empty());
        assert_eq!(m.pending_text(), "Bonjour Paul. ça va ?");
        assert_eq!(m.handle(E::End), vec![inject("Bonjour Paul. Ça va ? ")]);
        assert_eq!(m.pending_text(), "");
        assert_eq!(m.history().last_len(), 22);
    }

    #[test]
    fn at_end_prefers_cleaned_text_and_keeps_segment_order() {
        let mut m = machine(InjectionPolicy::AtEnd);
        let actions = m.handle_all([
            E::Start,
            fin(2, "deux"),
            fin(1, "un euh"),
            clean(1, "un"),
            // A late final must not override the cleaned text.
            fin(1, "un euh"),
            E::End,
        ]);
        assert_eq!(actions, vec![inject("Un deux ")]);
    }

    #[test]
    fn at_end_with_nothing_buffered_is_a_noop() {
        let mut m = machine(InjectionPolicy::AtEnd);
        assert!(m.handle_all([E::Start, E::End]).is_empty());
        assert!(m.handle_all([E::Start, clean(1, "   "), E::End]).is_empty());
        assert!(m.handle(E::End).is_empty());
    }

    #[test]
    fn events_after_end_for_injected_segments_are_ignored() {
        let mut m = machine(InjectionPolicy::AtEnd);
        m.handle_all([E::Start, fin(1, "bonjour."), E::End]);
        assert!(m.handle(clean(1, "Bonjour !")).is_empty());
        assert!(m.handle(E::End).is_empty());
    }

    #[test]
    fn at_end_erase_before_injection_edits_the_buffer() {
        let mut m = machine(InjectionPolicy::AtEnd);
        let actions = m.handle_all([
            E::Start,
            clean(1, "Bonjour Paul."),
            clean(2, "Rendez-vous lundi."),
            E::Erase,
            clean(3, "Rendez-vous mardi."),
            E::End,
        ]);
        assert_eq!(actions, vec![inject("Bonjour Paul. Rendez-vous mardi. ")]);
    }

    #[test]
    fn erase_skips_empty_buffered_utterances() {
        let mut m = machine(InjectionPolicy::AtEnd);
        let actions = m.handle_all([
            E::Start,
            clean(1, "Bonjour."),
            clean(2, "Au revoir."),
            clean(3, ""),
            E::Erase,
            E::End,
        ]);
        assert_eq!(actions, vec![inject("Bonjour. ")]);
    }

    #[test]
    fn undo_of_a_buffer_erase_restores_the_utterance() {
        let mut m = machine(InjectionPolicy::AtEnd);
        let actions = m.handle_all([
            E::Start,
            clean(1, "Un."),
            clean(2, "Deux."),
            E::Erase,
            E::UndoErase,
            E::End,
        ]);
        assert_eq!(actions, vec![inject("Un. Deux. ")]);
        // The buffer erase cannot be undone once the dictation ended.
        let mut m = machine(InjectionPolicy::AtEnd);
        let actions = m.handle_all([
            E::Start,
            clean(1, "Un."),
            clean(2, "Deux."),
            E::Erase,
            E::End,
            E::UndoErase,
        ]);
        assert_eq!(actions, vec![inject("Un. ")]);
    }

    #[test]
    fn erase_after_injection_sends_exact_backspaces() {
        let mut m = machine(InjectionPolicy::AtEnd);
        m.handle_all([E::Start, clean(1, "déjà testé ?"), E::End]);
        assert_eq!(m.history().last().unwrap().text, "Déjà testé ? ");
        assert_eq!(m.handle(E::Erase), vec![Backspace(13)]);
        // Capped to the last injection: a second erase does nothing.
        assert!(m.handle(E::Erase).is_empty());
    }

    #[test]
    fn erase_after_injection_is_undoable() {
        let mut m = machine(InjectionPolicy::AtEnd);
        let text = field(
            &mut m,
            vec![
                E::Start,
                clean(1, "bonjour."),
                E::End,
                E::Erase,
                E::UndoErase,
            ],
        );
        assert_eq!(text, "Bonjour. ");
        // Undo is one-shot.
        assert!(m.handle(E::UndoErase).is_empty());
        // And the restored text can be erased again.
        assert_eq!(m.handle(E::Erase), vec![Backspace(9)]);
    }

    #[test]
    fn erase_with_no_history_is_a_noop() {
        let mut m = machine(InjectionPolicy::AtEnd);
        assert!(m.handle(E::Erase).is_empty());
        assert!(m.handle(E::UndoErase).is_empty());
    }

    #[test]
    fn previous_dictation_stays_erasable_after_start() {
        let mut m = machine(InjectionPolicy::AtEnd);
        m.handle_all([E::Start, clean(1, "premier."), E::End]);
        assert!(m.handle(E::Start).is_empty());
        assert_eq!(m.handle(E::Erase), vec![Backspace(9)]);
    }

    #[test]
    fn a_new_injection_cancels_the_undo() {
        let mut m = machine(InjectionPolicy::AtEnd);
        m.handle_all([E::Start, clean(1, "un."), E::End, E::Erase]);
        m.handle_all([E::Start, clean(1, "deux."), E::End]);
        assert!(m.handle(E::UndoErase).is_empty());
    }

    #[test]
    fn cancel_ignores_late_revisions_until_the_next_dictation() {
        for policy in [
            InjectionPolicy::AtEnd,
            InjectionPolicy::PerSentence,
            InjectionPolicy::LiveTyping,
        ] {
            let mut m = machine(policy);
            // Escape while speaking: the pipeline still flushes the
            // utterance (final, cleaned) and the session ends with `End`.
            let actions = m.handle_all([
                E::Start,
                partial(1, "bonjour"),
                E::Cancel,
                fin(1, "bonjour à tous"),
                clean(2, "deuxième phrase."),
                E::End,
            ]);
            let typed: Vec<&InjectionAction> = actions
                .iter()
                .filter(|a| matches!(a, InjectionAction::Inject(_)))
                .collect();
            // Live typing may have typed the stable prefix before Escape;
            // nothing is typed after it.
            if policy != InjectionPolicy::LiveTyping {
                assert!(actions.is_empty(), "{policy:?}: {actions:?}");
            }
            assert!(typed.len() <= 1, "{policy:?}: {actions:?}");
            assert_eq!(m.pending_text(), "");
            // The next dictation works normally.
            let mut f = RecordingInjector::default();
            f.apply(&m.handle_all([E::Start, clean(1, "ça marche."), E::End]))
                .unwrap();
            assert!(f.text.ends_with("Ça marche. "), "{policy:?}: {}", f.text);
        }
    }

    #[test]
    fn cancel_keeps_the_previous_dictation_erasable() {
        let mut m = machine(InjectionPolicy::AtEnd);
        m.handle_all([E::Start, clean(1, "premier."), E::End]);
        m.handle_all([E::Start, clean(1, "oups"), E::Cancel, E::End]);
        assert_eq!(m.handle(E::Erase), vec![InjectionAction::Backspace(9)]);
    }

    #[test]
    fn cancel_drops_the_buffer() {
        let mut m = machine(InjectionPolicy::AtEnd);
        let actions = m.handle_all([E::Start, clean(1, "oups"), E::Cancel, E::End]);
        assert!(actions.is_empty());
        assert_eq!(m.pending_text(), "");
    }

    #[test]
    fn segment_ids_can_be_reused_by_the_next_dictation() {
        let mut m = machine(InjectionPolicy::AtEnd);
        let mut f = RecordingInjector::default();
        f.apply(&m.handle_all([E::Start, clean(1, "un."), E::End]))
            .unwrap();
        f.apply(&m.handle_all([E::Start, clean(1, "deux."), E::End]))
            .unwrap();
        assert_eq!(f.text, "Un. Deux. ");
    }

    #[test]
    fn without_trailing_space_successive_injections_get_a_separator() {
        let mut m = InjectionMachine::new(MachineConfig {
            policy: InjectionPolicy::PerSentence,
            trailing_space: false,
            ..Default::default()
        });
        let text = field(
            &mut m,
            vec![
                E::Start,
                clean(1, "bonjour Paul"),
                clean(2, "comment ça va ?"),
                clean(3, "bien."),
                E::End,
            ],
        );
        assert_eq!(text, "Bonjour Paul comment ça va ? Bien.");
    }

    #[test]
    fn no_trailing_space_after_a_line_break() {
        let mut m = machine(InjectionPolicy::AtEnd);
        let actions = m.handle_all([E::Start, clean(1, "liste :\n"), E::End]);
        assert_eq!(actions, vec![inject("Liste : ")]);
        let mut m = machine(InjectionPolicy::PerSentence);
        let actions = m.handle_all([E::Start, clean(1, "a\nb\n")]);
        assert_eq!(actions, vec![inject("A\nB ")]);
    }

    #[test]
    fn french_typography_is_applied_before_injection() {
        let mut m = InjectionMachine::new(MachineConfig {
            normalize: NormalizeOptions {
                capitalize_sentences: true,
                french_spacing: FrenchSpacing::NoBreakSpace,
            },
            ..Default::default()
        });
        let actions = m.handle_all([E::Start, clean(1, "ça marche: déjà testé?"), E::End]);
        assert_eq!(actions, vec![inject("Ça marche\u{a0}: déjà testé\u{a0}? ")]);
    }

    // ---- PerSentence ----------------------------------------------------

    #[test]
    fn per_sentence_injects_each_cleaned_utterance() {
        let mut m = machine(InjectionPolicy::PerSentence);
        assert!(m.handle(E::Start).is_empty());
        assert!(m.handle(partial(1, "bonjour")).is_empty());
        assert!(m.handle(fin(1, "bonjour euh Paul.")).is_empty());
        assert_eq!(
            m.handle(clean(1, "bonjour Paul.")),
            vec![inject("Bonjour Paul. ")]
        );
        assert_eq!(m.handle(clean(2, "ça va ?")), vec![inject("Ça va ? ")]);
        assert!(m.handle(E::End).is_empty());
    }

    #[test]
    fn per_sentence_keeps_order_when_cleaning_finishes_out_of_order() {
        let mut m = machine(InjectionPolicy::PerSentence);
        m.handle_all([E::Start, fin(1, "un."), fin(2, "deux.")]);
        assert!(m.handle(clean(2, "deux.")).is_empty(), "waits for 1");
        assert_eq!(
            m.handle(clean(1, "un.")),
            vec![inject("Un. "), inject("Deux. ")]
        );
    }

    #[test]
    fn per_sentence_end_flushes_uncleaned_finals() {
        let mut m = machine(InjectionPolicy::PerSentence);
        let actions = m.handle_all([E::Start, fin(1, "un."), fin(2, "deux."), E::End]);
        assert_eq!(actions, vec![inject("Un. "), inject("Deux. ")]);
    }

    #[test]
    fn per_sentence_without_cleaning_injects_finals() {
        let mut m = InjectionMachine::new(MachineConfig {
            policy: InjectionPolicy::PerSentence,
            wait_for_cleaned: false,
            ..Default::default()
        });
        assert_eq!(
            m.handle_all([E::Start, fin(1, "un.")]),
            vec![inject("Un. ")]
        );
        // Too late: already injected, not revisable.
        assert!(m.handle(clean(1, "Un !")).is_empty());
    }

    #[test]
    fn per_sentence_erase_targets_buffer_then_last_sentence() {
        let mut m = machine(InjectionPolicy::PerSentence);
        let mut f = RecordingInjector::default();
        f.apply(&m.handle_all([E::Start, clean(1, "un."), clean(2, "deux.")]))
            .unwrap();
        // Utterance 3 is final but not cleaned: "efface ça" drops it.
        f.apply(&m.handle_all([fin(3, "trois."), E::Erase]))
            .unwrap();
        assert_eq!(f.text, "Un. Deux. ");
        // Nothing buffered any more: the last injected sentence is erased.
        assert_eq!(m.handle(E::Erase), vec![Backspace(6)]);
        f.apply(&[Backspace(6)]).unwrap();
        assert_eq!(f.text, "Un. ");
        // Capped: "Un. " stays.
        assert!(m.handle(E::Erase).is_empty());
        // The dropped utterance never comes back.
        assert!(m.handle(clean(3, "trois.")).is_empty());
    }

    #[test]
    fn per_sentence_undo_of_buffer_erase_puts_the_utterance_back_in_order() {
        let mut m = machine(InjectionPolicy::PerSentence);
        m.handle_all([E::Start, fin(1, "un."), clean(2, "deux.")]);
        // Utterance 2 (the latest) is dropped from the buffer…
        assert!(m.handle(E::Erase).is_empty());
        // …and put back: it still waits for utterance 1.
        assert!(m.handle(E::UndoErase).is_empty());
        assert_eq!(
            m.handle(clean(1, "un.")),
            vec![inject("Un. "), inject("Deux. ")]
        );
    }

    #[test]
    fn capitalization_continues_across_sentences() {
        let mut m = InjectionMachine::new(MachineConfig {
            policy: InjectionPolicy::PerSentence,
            trailing_space: false,
            ..Default::default()
        });
        let actions = m.handle_all([E::Start, clean(1, "on doit"), clean(2, "push la feature")]);
        assert_eq!(actions, vec![inject("On doit"), inject(" push la feature")]);
    }

    // ---- LiveTyping -----------------------------------------------------

    #[test]
    fn live_typing_types_the_stable_prefix() {
        let mut m = machine(InjectionPolicy::LiveTyping);
        assert!(m.handle(E::Start).is_empty());
        assert!(m.handle(partial(1, "")).is_empty());
        assert_eq!(m.handle(partial(1, "on")), vec![inject("On")]);
        assert_eq!(m.handle(partial(1, "on doit")), vec![inject(" doit")]);
        assert!(m.handle(partial(1, "on doit")).is_empty());
        assert_eq!(m.handle(fin(1, "on doit push.")), vec![inject(" push. ")]);
        assert!(m.handle(clean(1, "on doit push.")).is_empty());
        assert!(m.handle(E::End).is_empty());
    }

    #[test]
    fn live_typing_corrects_the_current_sentence_with_backspaces() {
        let mut m = machine(InjectionPolicy::LiveTyping);
        let text = field(
            &mut m,
            vec![
                E::Start,
                partial(1, "rendez-vous lundi non pardon mardi"),
                // Cleaning removes the self-repair.
                clean(1, "rendez-vous mardi."),
            ],
        );
        assert_eq!(text, "Rendez-vous mardi. ");
        let mut m = machine(InjectionPolicy::LiveTyping);
        m.handle(partial(1, "rendez-vous lundi non pardon mardi"));
        assert_eq!(
            m.handle(clean(1, "rendez-vous mardi.")),
            vec![Backspace(22), inject("mardi. ")]
        );
    }

    #[test]
    fn live_typing_never_revises_a_previous_sentence() {
        let mut m = machine(InjectionPolicy::LiveTyping);
        let mut f = RecordingInjector::default();
        f.apply(&m.handle_all([E::Start, fin(1, "un euh."), partial(2, "deux")]))
            .unwrap();
        assert_eq!(f.text, "Un euh. Deux");
        // The cleaned text of sentence 1 arrives too late.
        assert!(m.handle(clean(1, "un.")).is_empty());
        f.apply(&m.handle(fin(2, "deux."))).unwrap();
        assert_eq!(f.text, "Un euh. Deux. ");
    }

    #[test]
    fn live_typing_erase_deletes_the_current_sentence() {
        let mut m = machine(InjectionPolicy::LiveTyping);
        let mut f = RecordingInjector::default();
        f.apply(&m.handle_all([E::Start, fin(1, "un."), partial(2, "deux trois")]))
            .unwrap();
        let erase = m.handle(E::Erase);
        assert_eq!(erase, vec![Backspace(10)]);
        f.apply(&erase).unwrap();
        assert_eq!(f.text, "Un. ");
        // Further revisions of the erased sentence are ignored.
        assert!(m.handle(fin(2, "deux trois.")).is_empty());
        // Undo puts it back.
        f.apply(&m.handle(E::UndoErase)).unwrap();
        assert_eq!(f.text, "Un. Deux trois");
    }

    #[test]
    fn partials_are_ignored_by_other_policies() {
        for policy in [InjectionPolicy::AtEnd, InjectionPolicy::PerSentence] {
            let mut m = machine(policy);
            assert!(m.handle(partial(1, "bonjour")).is_empty());
            assert_eq!(m.pending_text(), "");
        }
    }

    #[test]
    fn diff_handles_multibyte_characters() {
        assert_eq!(diff_actions("Ça", "Ça va"), vec![inject(" va")]);
        assert_eq!(
            diff_actions("déjà vu", "déjà testé"),
            vec![Backspace(2), inject("testé")]
        );
        assert!(diff_actions("é", "é").is_empty());
    }

    // ---- Serialisation and ta-core --------------------------------------

    #[test]
    fn json_shapes() {
        let e: DictationEvent =
            serde_json::from_str(r#"{"type":"cleaned","segment_id":3,"text":"ok"}"#).unwrap();
        assert_eq!(e, clean(3, "ok"));
        let e: DictationEvent = serde_json::from_str(r#"{"type":"erase"}"#).unwrap();
        assert_eq!(e, E::Erase);
        assert_eq!(
            serde_json::to_string(&Backspace(4)).unwrap(),
            r#"{"type":"backspace","value":4}"#
        );
        assert_eq!(
            serde_json::to_string(&InjectionPolicy::PerSentence).unwrap(),
            r#""per_sentence""#
        );
        let c: MachineConfig = serde_json::from_str(r#"{"policy":"live_typing"}"#).unwrap();
        assert_eq!(c.policy, InjectionPolicy::LiveTyping);
        assert!(c.trailing_space && c.wait_for_cleaned);
    }

    #[test]
    fn events_from_ta_core_segments() {
        use ta_core::audio::Track;
        use ta_core::edit::{Edit, EditReason};
        use ta_core::transcript::Word;

        let words = ["rendez-vous", "lundi", "non", "pardon", "mardi"]
            .iter()
            .enumerate()
            .map(|(i, w)| Word::new(*w, i as f64, i as f64 + 0.5))
            .collect();
        let mut seg = Segment {
            id: 7,
            rev: 1,
            state: SegmentState::Provisional,
            track: Track::Mic,
            speaker: None,
            words,
            stable_len: 2,
            edits: vec![],
        };
        assert_eq!(
            DictationEvent::from_segment(&seg),
            partial(7, "rendez-vous lundi")
        );
        seg.stable_len = 99;
        assert_eq!(
            DictationEvent::from_segment(&seg),
            partial(7, "rendez-vous lundi non pardon mardi")
        );
        seg.state = SegmentState::Final;
        assert_eq!(
            DictationEvent::from_segment(&seg),
            fin(7, "rendez-vous lundi non pardon mardi")
        );
        seg.state = SegmentState::Cleaned;
        seg.edits = vec![Edit::delete(1, 4, EditReason::SelfRepair)];
        assert_eq!(
            DictationEvent::from_segment(&seg),
            clean(7, "rendez-vous mardi")
        );
    }
}
