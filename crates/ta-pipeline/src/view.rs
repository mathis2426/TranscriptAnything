//! A consumer-side view of the live transcript, as the UI keeps it: it
//! applies `SegmentUpdated` events and ignores stale revisions (`rev` not
//! greater than the one already shown).

use std::collections::BTreeMap;

use ta_core::transcript::Segment;

use crate::events::LiveEvent;

#[derive(Debug, Clone, Default)]
pub struct TranscriptView {
    segments: BTreeMap<u64, Segment>,
    stale_ignored: u64,
}

impl TranscriptView {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies a revision. Returns `false` when it is stale and ignored.
    pub fn apply_segment(&mut self, seg: &Segment) -> bool {
        if let Some(cur) = self.segments.get(&seg.id)
            && cur.rev >= seg.rev
        {
            self.stale_ignored += 1;
            return false;
        }
        self.segments.insert(seg.id, seg.clone());
        true
    }

    /// Applies an event; non-segment events are ignored (returns `false`).
    pub fn apply(&mut self, ev: &LiveEvent) -> bool {
        ev.segment().is_some_and(|s| self.apply_segment(s))
    }

    pub fn segments(&self) -> impl Iterator<Item = &Segment> {
        self.segments.values()
    }

    pub fn get(&self, id: u64) -> Option<&Segment> {
        self.segments.get(&id)
    }

    pub fn stale_ignored(&self) -> u64 {
        self.stale_ignored
    }

    /// Verbatim (or cleaned) text of the non-empty segments, one per line.
    pub fn text(&self, cleaned: bool) -> String {
        self.segments
            .values()
            .filter(|s| !s.words.is_empty())
            .map(|s| if cleaned { s.clean() } else { s.verbatim() })
            .collect::<Vec<_>>()
            .join("\n")
    }
}
