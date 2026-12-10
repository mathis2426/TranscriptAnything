//! Builds the meeting transcript from the two transcribed tracks.
//!
//! - Speakers by track (no diarization model in v1): the microphone is
//!   « Moi », the system audio is « Participants ».
//! - Hook for a diarizer: [`merge_tracks`] takes the speaker turns of the
//!   system track (`ta_core::diarize::Diarizer` on `system.wav`); each
//!   system segment then gets the speaker it overlaps most. `ta-diarize` is
//!   a stub today, so the job passes `None`.
//! - Echo: the same sentence heard on both tracks (the call app plays the
//!   user's voice back, or the microphone picks up the loudspeakers) is kept
//!   once — see [`EchoOptions`].

use std::collections::HashMap;

use ta_core::audio::Track;
use ta_core::diarize::SpeakerTurn;
use ta_core::transcript::{Segment, Speaker, SpeakerId};

pub const ME_LABEL: &str = "Moi";
pub const OTHERS_LABEL: &str = "Participants";
pub const ME: SpeakerId = SpeakerId(0);
pub const OTHERS: SpeakerId = SpeakerId(1);

/// When two segments of different tracks are the same sentence.
///
/// Heuristic on the text only (no audio correlation in v1): the two
/// segments overlap in time and share most of their words. The copy that
/// starts later is the echo (sound reaches the second track through the
/// call app or the room, never earlier); at equal starts the system copy
/// is dropped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EchoOptions {
    /// Shorter sentences (« oui », « d'accord ») are never deduplicated:
    /// two people may really say them at once.
    pub min_words: usize,
    /// Share of common words (Dice coefficient on the words) from which two
    /// sentences are the same.
    pub min_similarity: f64,
    /// Time overlap, as a share of the shorter segment.
    pub min_overlap: f64,
    /// Starts closer than this are considered equal (seconds).
    pub same_start_s: f64,
}

impl Default for EchoOptions {
    fn default() -> Self {
        Self {
            min_words: 3,
            min_similarity: 0.7,
            min_overlap: 0.5,
            same_start_s: 0.05,
        }
    }
}

/// The merged segments, their speakers and how many echoes were dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct Merged {
    pub segments: Vec<Segment>,
    pub speakers: Vec<Speaker>,
    pub echoes_removed: usize,
}

fn speaker(id: SpeakerId, label: &str, track: Track) -> Speaker {
    Speaker {
        id,
        label: label.into(),
        name: None,
        track: Some(track),
    }
}

/// Lower-case words without punctuation.
fn norm_words(seg: &Segment) -> Vec<String> {
    seg.words
        .iter()
        .map(|w| {
            w.text
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Dice coefficient of two word multisets, in `[0, 1]`.
fn similarity(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for w in a {
        *counts.entry(w).or_default() += 1;
    }
    let mut common = 0;
    for w in b {
        if let Some(n) = counts.get_mut(w.as_str())
            && *n > 0
        {
            *n -= 1;
            common += 1;
        }
    }
    2.0 * common as f64 / (a.len() + b.len()) as f64
}

fn span(seg: &Segment) -> Option<(f64, f64)> {
    Some((seg.t0()?, seg.t1()?))
}

/// Time overlap as a share of the shorter segment.
fn overlap(a: (f64, f64), b: (f64, f64)) -> f64 {
    let inter = (a.1.min(b.1) - a.0.max(b.0)).max(0.0);
    let shorter = (a.1 - a.0).min(b.1 - b.0);
    if shorter <= 0.0 {
        return if a.0 <= b.1 && b.0 <= a.1 { 1.0 } else { 0.0 };
    }
    inter / shorter
}

/// Indexes of the echoes to drop: `(mic indexes, system indexes)`.
pub fn find_echoes(
    mic: &[Segment],
    system: &[Segment],
    opts: &EchoOptions,
) -> (Vec<usize>, Vec<usize>) {
    let mic_words: Vec<_> = mic.iter().map(norm_words).collect();
    let sys_words: Vec<_> = system.iter().map(norm_words).collect();
    let (mut drop_mic, mut drop_sys) = (Vec::new(), Vec::new());
    for (i, m) in mic.iter().enumerate() {
        let Some(ms) = span(m) else { continue };
        if mic_words[i].len() < opts.min_words {
            continue;
        }
        for (j, s) in system.iter().enumerate() {
            if drop_sys.contains(&j) {
                continue;
            }
            let Some(ss) = span(s) else { continue };
            if sys_words[j].len() < opts.min_words
                || overlap(ms, ss) < opts.min_overlap
                || similarity(&mic_words[i], &sys_words[j]) < opts.min_similarity
            {
                continue;
            }
            if ms.0 > ss.0 + opts.same_start_s {
                drop_mic.push(i);
            } else {
                drop_sys.push(j);
            }
            break;
        }
    }
    (drop_mic, drop_sys)
}

/// Speaker of a system segment from diarizer turns: the one it overlaps
/// most (`None`: no turn overlaps it).
fn turn_speaker(seg: &Segment, turns: &[SpeakerTurn]) -> Option<SpeakerId> {
    let (t0, t1) = span(seg)?;
    turns
        .iter()
        .map(|t| (t.speaker, (t1.min(t.t1) - t0.max(t.t0)).max(0.0)))
        .filter(|(_, d)| *d > 0.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(s, _)| s)
}

/// Merges the transcribed tracks into one timed list.
///
/// `system` is `None` when the system audio was not recorded. `system_turns`
/// (diarizer output, speaker ids of the diarizer) splits « Participants »
/// into « Participant 1 », « Participant 2 »…
pub fn merge_tracks(
    mic: Vec<Segment>,
    system: Option<Vec<Segment>>,
    system_turns: Option<&[SpeakerTurn]>,
    echo: &EchoOptions,
) -> Merged {
    let mut speakers = vec![speaker(ME, ME_LABEL, Track::Mic)];
    let recorded_system = system.is_some();
    let system = system.unwrap_or_default();
    let (drop_mic, drop_sys) = find_echoes(&mic, &system, echo);
    let echoes_removed = drop_mic.len() + drop_sys.len();

    let mut segments: Vec<Segment> = mic
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !drop_mic.contains(i))
        .map(|(_, mut s)| {
            s.track = Track::Mic;
            s.speaker = Some(ME);
            s
        })
        .collect();

    // Diarizer speaker id -> transcript speaker id (after « Moi »).
    let mut split: Vec<(SpeakerId, SpeakerId)> = Vec::new();
    for (j, mut s) in system.into_iter().enumerate() {
        if drop_sys.contains(&j) {
            continue;
        }
        s.track = Track::System;
        let diarized = system_turns.and_then(|turns| turn_speaker(&s, turns));
        s.speaker = Some(match diarized {
            None => OTHERS,
            Some(d) => match split.iter().find(|(k, _)| *k == d) {
                Some((_, id)) => *id,
                None => {
                    let id = SpeakerId(OTHERS.0 + 1 + split.len() as u32);
                    split.push((d, id));
                    id
                }
            },
        });
        segments.push(s);
    }

    if recorded_system {
        let others_used = segments.iter().any(|s| s.speaker == Some(OTHERS));
        if split.is_empty() || others_used {
            speakers.push(speaker(OTHERS, OTHERS_LABEL, Track::System));
        }
        for (n, (_, id)) in split.iter().enumerate() {
            speakers.push(speaker(
                *id,
                &format!("Participant {}", n + 1),
                Track::System,
            ));
        }
    }

    segments.sort_by(|a, b| {
        let key = |s: &Segment| s.t0().unwrap_or(f64::MAX);
        key(a).total_cmp(&key(b))
    });
    for (i, s) in segments.iter_mut().enumerate() {
        s.id = i as u64 + 1;
    }
    Merged {
        segments,
        speakers,
        echoes_removed,
    }
}

#[cfg(test)]
mod tests {
    use ta_core::transcript::{SegmentState, Word};

    use super::*;

    fn seg(t0: f64, text: &str) -> Segment {
        let words: Vec<Word> = text
            .split_whitespace()
            .enumerate()
            .map(|(i, w)| {
                let t = t0 + i as f64 * 0.3;
                Word::new(w, t, t + 0.25)
            })
            .collect();
        Segment {
            id: 99,
            rev: 1,
            state: SegmentState::Sealed,
            track: Track::File,
            speaker: None,
            stable_len: words.len(),
            words,
            edits: Vec::new(),
        }
    }

    fn texts(m: &Merged) -> Vec<(String, Option<SpeakerId>, Track)> {
        m.segments
            .iter()
            .map(|s| (s.verbatim(), s.speaker, s.track))
            .collect()
    }

    #[test]
    fn tracks_are_interleaved_by_time_with_their_speaker() {
        let mic = vec![seg(0.5, "bonjour à tous"), seg(9.0, "merci au revoir")];
        let sys = vec![seg(4.0, "on commence par le budget")];
        let m = merge_tracks(mic, Some(sys), None, &EchoOptions::default());
        assert_eq!(
            texts(&m),
            vec![
                ("bonjour à tous".into(), Some(ME), Track::Mic),
                (
                    "on commence par le budget".into(),
                    Some(OTHERS),
                    Track::System
                ),
                ("merci au revoir".into(), Some(ME), Track::Mic),
            ]
        );
        assert_eq!(
            m.segments.iter().map(|s| s.id).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        let labels: Vec<_> = m.speakers.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, [ME_LABEL, OTHERS_LABEL]);
        assert_eq!(m.echoes_removed, 0);
    }

    #[test]
    fn without_system_audio_only_me_is_listed() {
        let m = merge_tracks(
            vec![seg(0.0, "note pour moi")],
            None,
            None,
            &EchoOptions::default(),
        );
        assert_eq!(m.speakers.len(), 1);
        assert_eq!(m.segments[0].speaker, Some(ME));
    }

    #[test]
    fn my_voice_echoed_in_the_system_track_is_dropped() {
        let mic = vec![seg(1.0, "je propose de valider le budget")];
        // Played back by the call app 200 ms later, slightly misheard.
        let sys = vec![seg(1.2, "je propose de valider le budget.")];
        let m = merge_tracks(mic, Some(sys), None, &EchoOptions::default());
        assert_eq!(m.echoes_removed, 1);
        assert_eq!(texts(&m).len(), 1);
        assert_eq!(m.segments[0].speaker, Some(ME));
    }

    #[test]
    fn loudspeakers_heard_by_the_mic_are_dropped() {
        let mic = vec![seg(5.15, "il faut livrer avant vendredi")];
        let sys = vec![seg(5.0, "il faut livrer avant vendredi")];
        let m = merge_tracks(mic, Some(sys), None, &EchoOptions::default());
        assert_eq!(m.echoes_removed, 1);
        assert_eq!(m.segments[0].speaker, Some(OTHERS));
    }

    #[test]
    fn short_or_different_sentences_are_kept() {
        let mic = vec![seg(1.0, "oui"), seg(4.0, "je ne suis pas d'accord")];
        let sys = vec![seg(1.0, "oui"), seg(4.1, "on part sur la version deux")];
        let m = merge_tracks(mic, Some(sys), None, &EchoOptions::default());
        assert_eq!(m.echoes_removed, 0);
        assert_eq!(m.segments.len(), 4);
    }

    #[test]
    fn same_sentence_far_apart_is_not_an_echo() {
        let mic = vec![seg(1.0, "on se revoit la semaine prochaine")];
        let sys = vec![seg(60.0, "on se revoit la semaine prochaine")];
        let m = merge_tracks(mic, Some(sys), None, &EchoOptions::default());
        assert_eq!(m.echoes_removed, 0);
    }

    #[test]
    fn diarizer_turns_split_the_participants() {
        let sys = vec![
            seg(0.0, "bonjour"),
            seg(5.0, "salut"),
            seg(10.0, "re bonjour"),
            seg(30.0, "hors tour"),
        ];
        let turns = [
            SpeakerTurn {
                t0: 0.0,
                t1: 4.0,
                speaker: SpeakerId(7),
            },
            SpeakerTurn {
                t0: 4.5,
                t1: 9.0,
                speaker: SpeakerId(3),
            },
            SpeakerTurn {
                t0: 9.5,
                t1: 12.0,
                speaker: SpeakerId(7),
            },
        ];
        let m = merge_tracks(Vec::new(), Some(sys), Some(&turns), &EchoOptions::default());
        let ids: Vec<_> = m.segments.iter().map(|s| s.speaker.unwrap().0).collect();
        assert_eq!(ids, [2, 3, 2, 1]);
        let labels: Vec<_> = m.speakers.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(
            labels,
            [ME_LABEL, OTHERS_LABEL, "Participant 1", "Participant 2"]
        );
    }
}
