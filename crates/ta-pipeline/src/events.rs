//! Events produced by the live pipeline and the queues that carry them.
//!
//! `ta_core::job::JobEvent` has no warning variant: [`LiveNotice`] is a local
//! extension (to move into `ta-core` if the orchestrator agrees).

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use ta_core::job::JobEvent;
use ta_core::transcript::{Segment, SegmentState};

/// Why the pipeline degraded its behaviour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveWarning {
    /// The LLM cleaning queue is saturated: rules now, LLM at the end.
    CleaningDeferred { queue_len: usize, threshold: usize },
    /// The LLM cleaning queue is saturated: rules only.
    CleaningDisabled { queue_len: usize, threshold: usize },
    /// The queue went back under half the threshold: live LLM again.
    CleaningResumed { queue_len: usize },
    /// An engine failed; the pipeline fell back (pass-1 words, verbatim…).
    EngineError { pass: u8, error: String },
    /// Audio at an unexpected sample rate was dropped.
    UnsupportedAudio { sample_rate: u32 },
}

/// Pipeline notices that are not `JobEvent`s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LiveNotice {
    Warning {
        job_id: String,
        /// Milliseconds since the session start.
        t_ms: f64,
        warning: LiveWarning,
    },
    /// The segment starts with "efface ça / scratch that" aimed at the
    /// previous injection (`CleanReport::erase_previous`, for `ta-dictate`).
    ErasePreviousInjection { job_id: String, segment_id: u64 },
}

/// Everything the pipeline emits, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LiveEvent {
    Job(JobEvent),
    Notice(LiveNotice),
}

impl LiveEvent {
    /// The segment carried by a `SegmentUpdated` event.
    pub fn segment(&self) -> Option<&Segment> {
        match self {
            LiveEvent::Job(JobEvent::SegmentUpdated { segment, .. }) => Some(segment),
            _ => None,
        }
    }

    pub fn warning(&self) -> Option<&LiveWarning> {
        match self {
            LiveEvent::Notice(LiveNotice::Warning { warning, .. }) => Some(warning),
            _ => None,
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// FIFO shared by producer and worker threads. `pop_blocking` returns `None`
/// once the queue is closed and empty.
pub(crate) struct WorkQueue<T> {
    state: Mutex<(VecDeque<T>, bool)>,
    cv: Condvar,
}

impl<T> WorkQueue<T> {
    pub fn new() -> Self {
        Self {
            state: Mutex::new((VecDeque::new(), false)),
            cv: Condvar::new(),
        }
    }

    pub fn push(&self, item: T) {
        lock(&self.state).0.push_back(item);
        self.cv.notify_one();
    }

    pub fn len(&self) -> usize {
        lock(&self.state).0.len()
    }

    pub fn try_pop(&self) -> Option<T> {
        lock(&self.state).0.pop_front()
    }

    pub fn pop_blocking(&self) -> Option<T> {
        let mut st = lock(&self.state);
        loop {
            if let Some(item) = st.0.pop_front() {
                return Some(item);
            }
            if st.1 {
                return None;
            }
            st = self.cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    pub fn close(&self) {
        lock(&self.state).1 = true;
        self.cv.notify_all();
    }
}

struct OutState {
    events: VecDeque<LiveEvent>,
    closed: bool,
    dropped_stale: u64,
}

/// Output queue. It drops stale partials: when a new revision of a segment
/// is pushed, queued *provisional* revisions of that segment that the
/// consumer has not read yet are discarded. Final, cleaned and sealed
/// revisions are always delivered.
pub(crate) struct Outbox {
    state: Mutex<OutState>,
    cv: Condvar,
}

impl Outbox {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(OutState {
                events: VecDeque::new(),
                closed: false,
                dropped_stale: 0,
            }),
            cv: Condvar::new(),
        }
    }

    pub fn push(&self, ev: LiveEvent) {
        let mut st = lock(&self.state);
        if let Some(seg) = ev.segment() {
            let id = seg.id;
            let before = st.events.len();
            st.events.retain(|e| {
                !e.segment()
                    .is_some_and(|s| s.id == id && s.state == SegmentState::Provisional)
            });
            st.dropped_stale += (before - st.events.len()) as u64;
        }
        st.events.push_back(ev);
        drop(st);
        self.cv.notify_all();
    }

    pub fn close(&self) {
        lock(&self.state).closed = true;
        self.cv.notify_all();
    }

    pub fn dropped_stale(&self) -> u64 {
        lock(&self.state).dropped_stale
    }
}

/// Consumer handle on the pipeline output (cloneable; clones share the
/// queue, each event is delivered once).
#[derive(Clone)]
pub struct EventStream {
    pub(crate) outbox: Arc<Outbox>,
}

impl EventStream {
    pub fn try_recv(&self) -> Option<LiveEvent> {
        lock(&self.outbox.state).events.pop_front()
    }

    /// Waits up to `timeout` for an event. `None` on timeout or when the
    /// pipeline is finished and the queue is empty.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<LiveEvent> {
        let deadline = Instant::now() + timeout;
        let mut st = lock(&self.outbox.state);
        loop {
            if let Some(ev) = st.events.pop_front() {
                return Some(ev);
            }
            let now = Instant::now();
            if st.closed || now >= deadline {
                return None;
            }
            st = self
                .outbox
                .cv
                .wait_timeout(st, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Everything queued now.
    pub fn drain(&self) -> Vec<LiveEvent> {
        lock(&self.outbox.state).events.drain(..).collect()
    }

    pub fn is_closed(&self) -> bool {
        let st = lock(&self.outbox.state);
        st.closed && st.events.is_empty()
    }

    /// Provisional revisions dropped because a newer one superseded them
    /// before they were read.
    pub fn dropped_stale(&self) -> u64 {
        self.outbox.dropped_stale()
    }
}

#[cfg(test)]
mod tests {
    use ta_core::audio::Track;

    use super::*;

    fn seg(id: u64, rev: u32, state: SegmentState) -> LiveEvent {
        LiveEvent::Job(JobEvent::SegmentUpdated {
            job_id: "j".into(),
            segment: Segment {
                id,
                rev,
                state,
                track: Track::Mic,
                speaker: None,
                words: vec![],
                stable_len: 0,
                edits: vec![],
            },
        })
    }

    #[test]
    fn stale_partials_are_dropped_but_finals_kept() {
        let out = Arc::new(Outbox::new());
        let rx = EventStream {
            outbox: out.clone(),
        };
        out.push(seg(1, 1, SegmentState::Provisional));
        out.push(seg(2, 1, SegmentState::Provisional));
        out.push(seg(1, 2, SegmentState::Provisional));
        out.push(seg(1, 3, SegmentState::Final));
        out.push(seg(1, 4, SegmentState::Cleaned));
        let got: Vec<(u64, u32)> = rx
            .drain()
            .iter()
            .map(|e| (e.segment().unwrap().id, e.segment().unwrap().rev))
            .collect();
        assert_eq!(got, [(2, 1), (1, 3), (1, 4)]);
        assert_eq!(rx.dropped_stale(), 2);
    }

    #[test]
    fn notices_serialize_with_a_type_tag() {
        let ev = LiveEvent::Notice(LiveNotice::Warning {
            job_id: "j".into(),
            t_ms: 12.0,
            warning: LiveWarning::CleaningDeferred {
                queue_len: 4,
                threshold: 3,
            },
        });
        let json = serde_json::to_string(&ev).unwrap();
        assert!(json.starts_with(r#"{"type":"warning""#), "{json}");
        assert!(json.contains(r#""kind":"cleaning_deferred""#));
        assert_eq!(serde_json::from_str::<LiveEvent>(&json).unwrap(), ev);
    }

    #[test]
    fn work_queue_closes() {
        let q = WorkQueue::new();
        q.push(1);
        q.close();
        assert_eq!(q.pop_blocking(), Some(1));
        assert_eq!(q.pop_blocking(), None);
    }
}
