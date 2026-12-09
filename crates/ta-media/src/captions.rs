//! Existing subtitles instead of a transcription: which track to take
//! ([`choose_subtitles`]), WebVTT / SubRip parsing ([`parse_subtitles`]) and
//! transcript segments ([`segments_from_lines`]).
//!
//! YouTube automatic captions are WebVTT files written for a two-line
//! « rolling » display: every cue repeats the previous line above the new
//! one, the new line carries word timings (`<00:00:01.234><c> word</c>`),
//! and a 10 ms cue repeats the finished line alone. [`parse_subtitles`]
//! keeps each line once, with the timing of its words.
//!
//! Pure functions: nothing here touches the disk or the network.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use ta_core::audio::Track;
use ta_core::transcript::{Segment, SegmentState, Word};

use crate::youtube::VideoInfo;

// ------------------------------------------------------------- choosing

/// The subtitle track to download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleChoice {
    /// Key of the track in the yt-dlp metadata (`fr`, `en-orig`, `fr-FR`),
    /// passed to `--sub-langs`.
    pub key: String,
    /// Language code of the track (`key` without `-orig`).
    pub lang: String,
    /// YouTube's automatic captions (speech recognition on YouTube's side)
    /// rather than subtitles written by the author.
    pub automatic: bool,
}

/// `fr-FR` → `fr`, `en_US` → `en`, `fr-orig` → `fr` (lower case).
pub fn primary_lang(code: &str) -> String {
    code.split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn looks_like_lang(code: &str) -> bool {
    (2..=3).contains(&code.len()) && code.chars().all(|c| c.is_ascii_lowercase())
}

/// Spoken language of the video: the `language` field of yt-dlp, else the
/// language of the original automatic captions (`<lang>-orig`).
pub fn original_language(info: &VideoInfo) -> Option<String> {
    info.language
        .as_deref()
        .map(primary_lang)
        .filter(|l| !l.is_empty())
        .or_else(|| {
            info.automatic_caption_langs
                .iter()
                .find_map(|k| k.strip_suffix("-orig"))
                .map(primary_lang)
        })
}

/// Whether an automatic-caption key is a machine translation (YouTube
/// translates its captions into any language: `fr` of an English video,
/// `de-fr` = German translated from French).
fn is_translation(key: &str, original: Option<&str>, keys: &[String]) -> bool {
    if key.ends_with("-orig") {
        return false;
    }
    match original {
        Some(orig) => primary_lang(key) != orig,
        None => key.split_once('-').is_some_and(|(to, from)| {
            looks_like_lang(from) && to != from && keys.iter().any(|k| k == from)
        }),
    }
}

/// Author subtitles in `lang`: the exact key first, then regional variants.
fn author_track(info: &VideoInfo, lang: &str) -> Option<SubtitleChoice> {
    let key = info
        .subtitle_langs
        .iter()
        .find(|k| k.eq_ignore_ascii_case(lang))
        .or_else(|| info.subtitle_langs.iter().find(|k| primary_lang(k) == lang))?;
    Some(SubtitleChoice {
        key: key.clone(),
        lang: key.clone(),
        automatic: false,
    })
}

/// Original (not translated) automatic captions in `lang`.
fn automatic_track(info: &VideoInfo, lang: &str, original: Option<&str>) -> Option<SubtitleChoice> {
    let keys = &info.automatic_caption_langs;
    let usable = |k: &&String| primary_lang(k) == lang && !is_translation(k, original, keys);
    let orig_key = format!("{lang}-orig");
    let key = keys
        .iter()
        .find(|k| **k == orig_key)
        .or_else(|| keys.iter().filter(usable).find(|k| *k == lang))
        .or_else(|| keys.iter().find(usable))?;
    Some(SubtitleChoice {
        key: key.clone(),
        lang: key.strip_suffix("-orig").unwrap_or(key).to_owned(),
        automatic: true,
    })
}

/// Picks the subtitles to use instead of transcribing, `None` if there are
/// none worth taking. `targets`: wanted languages, in order (`["fr"]`,
/// `["fr", "en"]`).
///
/// Order: author subtitles in a target language → YouTube automatic
/// captions in a target language (never a machine translation) → author
/// subtitles in the video's original language → automatic captions in the
/// original language.
pub fn choose_subtitles(info: &VideoInfo, targets: &[String]) -> Option<SubtitleChoice> {
    let original = original_language(info);
    let targets: Vec<String> = targets.iter().map(|t| primary_lang(t)).collect();
    targets
        .iter()
        .find_map(|t| author_track(info, t))
        .or_else(|| {
            targets
                .iter()
                .find_map(|t| automatic_track(info, t, original.as_deref()))
        })
        .or_else(|| {
            let orig = original.as_deref()?;
            author_track(info, orig).or_else(|| automatic_track(info, orig, Some(orig)))
        })
}

// -------------------------------------------------------------- parsing

/// A subtitle cue as written in the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    /// Raw text (tags and entities included), lines separated by `\n`.
    pub text: String,
}

/// A line of text said once, with its words timed.
#[derive(Debug, Clone, PartialEq)]
pub struct CaptionLine {
    pub t0: f64,
    pub t1: f64,
    pub words: Vec<Word>,
    /// The line starts with a speaker change (`>>` in YouTube captions).
    pub speaker_change: bool,
}

impl CaptionLine {
    pub fn text(&self) -> String {
        ta_core::transcript::join_words(self.words.iter().map(|w| w.text.as_str()))
    }
}

/// `01:02:03.456`, `02:03.456`, `01:02:03,456` (SubRip) → seconds.
pub fn parse_timestamp(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    let (h, m, sec) = match parts.as_slice() {
        [h, m, s] => (h.parse::<u64>().ok()?, m.parse::<u64>().ok()?, *s),
        [m, s] => (0, m.parse::<u64>().ok()?, *s),
        _ => return None,
    };
    let (whole, frac) = sec.split_once('.').unwrap_or((sec, "0"));
    if whole.is_empty() || !whole.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if !frac.chars().all(|c| c.is_ascii_digit()) || m >= 60 {
        return None;
    }
    let secs: f64 = format!("{whole}.{frac}").parse().ok()?;
    (secs < 60.0).then(|| (h * 3600 + m * 60) as f64 + secs)
}

/// Parses the `start --> end [settings]` line of a cue.
fn parse_timing(line: &str) -> Option<(f64, f64)> {
    let (a, b) = line.split_once("-->")?;
    let start = parse_timestamp(a)?;
    let end = parse_timestamp(b.split_whitespace().next()?)?;
    Some((start, end.max(start)))
}

/// Cues of a WebVTT or SubRip file (both are blocks separated by blank
/// lines, with a `-->` timing line). Headers, `NOTE`, `STYLE` and `REGION`
/// blocks and malformed blocks are skipped.
pub fn parse_cues(text: &str) -> Vec<Cue> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let text = text.replace('\r', "\n");
    let mut cues = Vec::new();
    for block in text.split("\n\n") {
        let lines: Vec<&str> = block.lines().collect();
        let Some(i) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let first = lines.first().map(|l| l.trim()).unwrap_or_default();
        if first.starts_with("NOTE") || first == "STYLE" || first == "REGION" {
            continue;
        }
        let Some((start, end)) = parse_timing(lines[i]) else {
            continue;
        };
        let body = lines[i + 1..].join("\n");
        if body.trim().is_empty() {
            continue;
        }
        cues.push(Cue {
            start,
            end,
            text: body,
        });
    }
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    cues
}

/// Decodes the HTML entities used in subtitle files.
pub fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest.find(';').filter(|&j| j <= 10).and_then(|j| {
            let name = &rest[1..j];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "lrm" | "rlm" => Some('\u{200b}'),
                _ => name
                    .strip_prefix("#x")
                    .or_else(|| name.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            }?;
            Some((c, j + 1))
        });
        match decoded {
            Some((c, len)) => {
                if c != '\u{200b}' {
                    out.push(c);
                }
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Pieces of a cue line: text with the time it starts at, when an inline
/// `<00:00:01.234>` tag gives it. Other tags (`<c>`, `<i>`, `<v Bob>`,
/// `<font …>`) and ASS overrides (`{\an8}`) are dropped.
fn timed_pieces(line: &str) -> Vec<(String, Option<f64>)> {
    let mut pieces: Vec<(String, Option<f64>)> = vec![(String::new(), None)];
    let mut rest = line;
    loop {
        let next = rest.find(['<', '{']);
        let Some(i) = next else {
            pieces.last_mut().expect("never empty").0.push_str(rest);
            break;
        };
        pieces
            .last_mut()
            .expect("never empty")
            .0
            .push_str(&rest[..i]);
        let open = rest.as_bytes()[i];
        let close = if open == b'<' { '>' } else { '}' };
        let Some(j) = rest[i..].find(close) else {
            // A lone `<` or `{` is text.
            pieces
                .last_mut()
                .expect("never empty")
                .0
                .push_str(&rest[i..]);
            break;
        };
        let tag = &rest[i + 1..i + j];
        let is_ass = open == b'{' && tag.starts_with('\\');
        if open == b'<' {
            if let Some(t) = parse_timestamp(tag) {
                pieces.push((String::new(), Some(t)));
            }
        } else if !is_ass {
            // `{…}` that is not an ASS override is text.
            pieces
                .last_mut()
                .expect("never empty")
                .0
                .push_str(&rest[i..=i + j]);
        }
        rest = &rest[i + j + 1..];
    }
    pieces
        .into_iter()
        .map(|(text, t)| (decode_entities(&text), t))
        .collect()
}

/// Removes sound annotations (`[Musique]`, `[Applause]`) and music notes.
fn strip_annotations(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    for c in text.chars() {
        match c {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            '♪' | '♫' | '\u{200b}' => {}
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// Words of one displayed line, with their start time when known.
fn line_tokens(line: &str) -> (Vec<(String, Option<f64>)>, bool) {
    let mut tokens: Vec<(String, Option<f64>)> = Vec::new();
    for (text, t) in timed_pieces(line) {
        let text = strip_annotations(&text);
        for (k, word) in text.split_whitespace().enumerate() {
            tokens.push((word.to_owned(), if k == 0 { t } else { None }));
        }
    }
    // YouTube marks a speaker change with `>>`; dialogue lines with `- `.
    let mut speaker_change = false;
    while let Some((first, t)) = tokens.first().cloned() {
        if first == ">>" || first == "-" || first == "–" {
            speaker_change = true;
            tokens.remove(0);
            if let (Some(next), Some(t)) = (tokens.first_mut(), t) {
                next.1.get_or_insert(t);
            }
        } else if let Some(stripped) = first.strip_prefix(">>").filter(|s| !s.is_empty()) {
            speaker_change = true;
            tokens[0].0 = stripped.to_owned();
            break;
        } else {
            break;
        }
    }
    (tokens, speaker_change)
}

fn normalize(tokens: &[(String, Option<f64>)]) -> String {
    tokens
        .iter()
        .map(|(w, _)| w.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Times the tokens of a line shown from `start` to `end`: known starts are
/// kept (clamped, never going back), the others are spread by length.
fn time_words(tokens: Vec<(String, Option<f64>)>, start: f64, end: f64) -> Vec<Word> {
    let n = tokens.len();
    let mut t0: Vec<Option<f64>> = tokens.iter().map(|(_, t)| *t).collect();
    t0[0] = Some(t0[0].unwrap_or(start));
    let mut last = start;
    for t in t0.iter_mut().flatten() {
        *t = t.clamp(last, end);
        last = *t;
    }
    // Spread the unknown starts between their known neighbours.
    let mut i = 0;
    while i < n {
        if t0[i].is_some() {
            i += 1;
            continue;
        }
        let from = i - 1; // t0[0] is always known.
        let to = (i..n).find(|&k| t0[k].is_some());
        let (a, b) = (
            t0[from].unwrap_or(start),
            to.and_then(|k| t0[k]).unwrap_or(end),
        );
        let last = to.unwrap_or(n);
        let weights: Vec<f64> = (from..last)
            .map(|k| tokens[k].0.chars().count().max(1) as f64 + 1.0)
            .collect();
        let total: f64 = weights.iter().sum();
        let mut acc = a;
        for (k, w) in (from..last).zip(&weights) {
            if k > from {
                t0[k] = Some(acc);
            }
            acc += (b - a) * w / total;
        }
        i = last;
    }
    let starts: Vec<f64> = t0.into_iter().map(|t| t.unwrap_or(start)).collect();
    tokens
        .into_iter()
        .enumerate()
        .map(|(k, (text, _))| {
            let t1 = starts.get(k + 1).copied().unwrap_or(end).max(starts[k]);
            Word::new(text, starts[k], t1)
        })
        .collect()
}

/// How many recent lines a repeated line is compared with.
const RECENT_LINES: usize = 3;

/// Lines of text of the cues, each said once: lines repeated by a rolling
/// display (YouTube automatic captions) or by a cue that only extends the
/// previous one are dropped; tags, entities and sound annotations removed.
pub fn caption_lines(cues: &[Cue]) -> Vec<CaptionLine> {
    let mut out: Vec<CaptionLine> = Vec::new();
    let mut recent: VecDeque<String> = VecDeque::new();
    for cue in cues {
        let mut tokens: Vec<(String, Option<f64>)> = Vec::new();
        let mut speaker_change = false;
        for raw in cue.text.lines() {
            let (line, change) = line_tokens(raw);
            if line.is_empty() {
                continue;
            }
            let key = normalize(&line);
            if recent.contains(&key) {
                continue;
            }
            if recent.len() == RECENT_LINES {
                recent.pop_front();
            }
            recent.push_back(key);
            if tokens.is_empty() {
                speaker_change = change;
            }
            tokens.extend(line);
        }
        if tokens.is_empty() {
            continue;
        }
        // A cue that starts before the previous line ended (rolling
        // display): the new line starts where its first word does.
        let start = match out.last() {
            Some(prev) => cue.start.max(prev.t0),
            None => cue.start,
        };
        let end = cue.end.max(start);
        let words = time_words(tokens, start, end);
        out.push(CaptionLine {
            t0: words.first().map_or(start, |w| w.t0),
            t1: end,
            words,
            speaker_change,
        });
    }
    out
}

/// Timed lines of a WebVTT or SubRip file.
pub fn parse_subtitles(text: &str) -> Vec<CaptionLine> {
    caption_lines(&parse_cues(text))
}

// ------------------------------------------------------------- segments

/// How lines are grouped into transcript segments.
#[derive(Debug, Clone, PartialEq)]
pub struct MergeOptions {
    /// A segment shorter than this is closed only by a long pause or a
    /// speaker change.
    pub min_s: f64,
    /// Closed at the next line boundary past this duration.
    pub soft_max_s: f64,
    /// Never longer than this (unless one line is).
    pub max_s: f64,
    /// A pause this long between two lines closes a segment of `min_s`.
    pub pause_s: f64,
    /// A pause this long always closes the segment.
    pub long_pause_s: f64,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            min_s: 5.0,
            soft_max_s: 15.0,
            max_s: 20.0,
            pause_s: 1.0,
            long_pause_s: 3.0,
        }
    }
}

fn ends_sentence(word: &str) -> bool {
    word.trim_end_matches(['"', '»', '\'', ')', '”', '’'])
        .ends_with(['.', '!', '?', '…'])
}

/// Groups caption lines into sentence-like segments of about 5 to 20 s.
pub fn segments_from_lines(lines: &[CaptionLine], opts: &MergeOptions) -> Vec<Segment> {
    let mut segments: Vec<Segment> = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    let close = |words: &mut Vec<Word>, segments: &mut Vec<Segment>| {
        if words.is_empty() {
            return;
        }
        let words = std::mem::take(words);
        segments.push(Segment {
            id: segments.len() as u64,
            rev: 0,
            state: SegmentState::Final,
            track: Track::File,
            speaker: None,
            stable_len: words.len(),
            words,
            edits: Vec::new(),
        });
    };
    for (i, line) in lines.iter().enumerate() {
        if line.words.is_empty() {
            continue;
        }
        if let Some(first) = words.first()
            && (line.speaker_change || line.t1 - first.t0 > opts.max_s)
        {
            close(&mut words, &mut segments);
        }
        words.extend(line.words.iter().cloned());
        let t0 = words.first().map_or(line.t0, |w| w.t0);
        let duration = line.t1 - t0;
        let next = lines.get(i + 1);
        let pause = next.map_or(f64::INFINITY, |n| n.t0 - line.t1);
        let sentence = line.words.last().is_some_and(|w| ends_sentence(&w.text));
        let done = next.is_none()
            || next.is_some_and(|n| n.speaker_change)
            || pause >= opts.long_pause_s
            || duration >= opts.soft_max_s
            || (duration >= opts.min_s && (sentence || pause >= opts.pause_s));
        if done {
            close(&mut words, &mut segments);
        }
    }
    close(&mut words, &mut segments);
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTO_VTT: &str = include_str!("../tests/fixtures/youtube_auto.fr.vtt");
    const AUTHOR_VTT: &str = include_str!("../tests/fixtures/author.en.vtt");
    const SRT: &str = include_str!("../tests/fixtures/author.fr.srt");

    fn info(language: Option<&str>, subs: &[&str], auto: &[&str]) -> VideoInfo {
        VideoInfo {
            id: "x".into(),
            title: "x".into(),
            duration_s: None,
            uploader: None,
            webpage_url: None,
            language: language.map(str::to_owned),
            is_live: false,
            chapters: Vec::new(),
            subtitle_langs: subs.iter().map(|s| s.to_string()).collect(),
            automatic_caption_langs: auto.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn langs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn pick(i: &VideoInfo, targets: &[&str]) -> Option<(String, bool)> {
        choose_subtitles(i, &langs(targets)).map(|c| (c.key, c.automatic))
    }

    #[test]
    fn author_subtitles_come_first() {
        let i = info(Some("fr"), &["en", "fr-FR"], &["fr-orig", "fr", "en"]);
        assert_eq!(pick(&i, &["fr"]), Some(("fr-FR".into(), false)));
        let i = info(Some("fr"), &["fr", "fr-CA"], &[]);
        assert_eq!(
            pick(&i, &["fr"]),
            Some(("fr".into(), false)),
            "exact key first"
        );
        // FR+EN mixed: French then English author subtitles, before any
        // automatic captions.
        let i = info(Some("en"), &["en"], &["en-orig", "en", "fr"]);
        assert_eq!(pick(&i, &["fr", "en"]), Some(("en".into(), false)));
    }

    #[test]
    fn automatic_captions_in_the_target_language_are_original_only() {
        let i = info(Some("fr"), &[], &["fr-orig", "fr", "en", "de-fr"]);
        let c = choose_subtitles(&i, &langs(&["fr"])).unwrap();
        assert_eq!(
            c,
            SubtitleChoice {
                key: "fr-orig".into(),
                lang: "fr".into(),
                automatic: true
            }
        );
        // English captions of a French video are a translation: not taken,
        // the original French captions are.
        assert_eq!(pick(&i, &["en"]), Some(("fr-orig".into(), true)));
        // Without `-orig` key, the plain key of the spoken language.
        let i = info(Some("fr"), &[], &["fr", "en"]);
        assert_eq!(pick(&i, &["fr"]), Some(("fr".into(), true)));
    }

    #[test]
    fn original_language_comes_last() {
        // English video, French profile: no French author subtitles, the
        // French automatic captions are translated → English author ones.
        let i = info(Some("en"), &["en"], &["en-orig", "fr"]);
        assert_eq!(pick(&i, &["fr"]), Some(("en".into(), false)));
        // Nothing but automatic captions: the original English ones.
        let i = info(Some("en"), &[], &["en-orig", "en", "fr", "de"]);
        assert_eq!(pick(&i, &["fr"]), Some(("en-orig".into(), true)));
        // Language unknown: deduced from `-orig`.
        let i = info(None, &[], &["es-orig", "fr"]);
        assert_eq!(original_language(&i).as_deref(), Some("es"));
        assert_eq!(pick(&i, &["fr"]), Some(("es-orig".into(), true)));
        // Unknown language, no hint: a plain target key is accepted, a
        // `<to>-<from>` translation is not.
        let i = info(None, &[], &["de-fr", "fr"]);
        assert_eq!(pick(&i, &["fr"]), Some(("fr".into(), true)));
        assert_eq!(pick(&i, &["de"]), None);
        // Nothing at all.
        assert_eq!(pick(&info(Some("fr"), &[], &[]), &["fr"]), None);
    }

    #[test]
    fn fixture_metadata_choice() {
        let i = crate::youtube::parse_info_json(include_str!("../tests/fixtures/ytdlp_info.json"))
            .unwrap();
        assert_eq!(pick(&i, &["fr"]), Some(("fr".into(), false)));
        assert_eq!(pick(&i, &["en"]), Some(("en".into(), false)));
    }

    #[test]
    fn timestamps() {
        assert_eq!(parse_timestamp("00:00:01.500"), Some(1.5));
        assert_eq!(parse_timestamp("01:02:03,250"), Some(3723.25));
        assert_eq!(parse_timestamp("02:03.000"), Some(123.0));
        assert_eq!(parse_timestamp("c"), None);
        assert_eq!(parse_timestamp("00:61:00.000"), None);
        assert_eq!(parse_timestamp("00:00:aa.000"), None);
        assert_eq!(
            parse_timing("00:00:01.000 --> 00:00:02.500 align:start position:0%"),
            Some((1.0, 2.5))
        );
    }

    #[test]
    fn entities_and_tags() {
        assert_eq!(
            decode_entities("Tom &amp; Jerry &lt;3 &#233;t&#xE9; &nbsp;x &bogus; & y"),
            "Tom & Jerry <3 été  x &bogus; & y"
        );
        let pieces =
            timed_pieces("<v Bob>Salut</v> <i>à</i><00:00:01.000><c> tous</c> {\\an8}&gt;");
        assert_eq!(
            pieces,
            vec![
                ("Salut à".to_string(), None),
                (" tous >".to_string(), Some(1.0)),
            ]
        );
        assert_eq!(strip_annotations("[Musique] ♪ la la ♪"), "  la la ");
    }

    #[test]
    fn youtube_rolling_captions_are_said_once() {
        let lines = parse_subtitles(AUTO_VTT);
        let texts: Vec<String> = lines.iter().map(CaptionLine::text).collect();
        assert_eq!(
            texts,
            [
                "bonjour à tous et bienvenue",
                "dans cette vidéo on va parler",
                "du budget de l'année prochaine",
                "et de la stratégie l'équipe & moi",
                "on a préparé trois points",
                "d'abord les chiffres",
            ]
        );
        // Each word is said once in the whole text.
        let all: Vec<&str> = lines
            .iter()
            .flat_map(|l| l.words.iter().map(|w| w.text.as_str()))
            .collect();
        assert_eq!(all.iter().filter(|w| **w == "bienvenue").count(), 1);
        // Word timings come from the inline tags.
        let first = &lines[0].words;
        assert_eq!(first[0].t0, 0.32);
        assert_eq!(first[1].t0, 0.88);
        assert_eq!(first[4].t0, 1.84);
        assert!(first.windows(2).all(|w| w[0].t1 <= w[1].t0 + 1e-9));
        assert!(lines.windows(2).all(|l| l[0].t0 <= l[1].t0));
        // The `>>` speaker change is kept as a flag.
        assert!(lines[4].speaker_change);
        assert!(!lines[3].speaker_change);
    }

    #[test]
    fn author_vtt_and_srt() {
        let lines = parse_subtitles(AUTHOR_VTT);
        let texts: Vec<String> = lines.iter().map(CaptionLine::text).collect();
        assert_eq!(
            texts,
            [
                "Hello everyone, and welcome.",
                "Today we talk about the budget for next year.",
                "Rock & roll!",
            ]
        );
        // Words are spread over the cue.
        let w = &lines[0].words;
        assert_eq!(w[0].t0, 1.0);
        assert!(w[3].t1 <= 3.5 + 1e-9 && w[3].t0 > w[2].t0);

        let lines = parse_subtitles(SRT);
        let texts: Vec<String> = lines.iter().map(CaptionLine::text).collect();
        assert_eq!(
            texts,
            [
                "Bonjour à tous.",
                "Aujourd'hui, nous parlons du budget de l'année prochaine.",
                "Ensuite, la stratégie.",
            ]
        );
        assert_eq!((lines[1].t0, lines[1].t1), (2.5, 7.0));
    }

    #[test]
    fn malformed_files_give_what_can_be_read() {
        assert!(parse_subtitles("").is_empty());
        assert!(parse_subtitles("WEBVTT\n\nNOTE x --> y\n").is_empty());
        let lines = parse_subtitles(
            "garbage\n\n00:00:01.000 --> nope\nx\n\n00:00:02.000 --> 00:00:03.000\nok\n",
        );
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text(), "ok");
    }

    fn line(t0: f64, t1: f64, text: &str) -> CaptionLine {
        let tokens = text
            .split_whitespace()
            .map(|w| (w.to_string(), None))
            .collect();
        CaptionLine {
            t0,
            t1,
            words: time_words(tokens, t0, t1),
            speaker_change: false,
        }
    }

    #[test]
    fn segments_are_sentence_like_and_bounded() {
        let opts = MergeOptions::default();
        // Punctuated subtitles: cut at the end of a sentence once 5 s long.
        let lines = vec![
            line(0.0, 2.0, "Bonjour à tous."),
            line(2.0, 4.0, "Nous parlons"),
            line(4.0, 6.0, "du budget."),
            line(6.0, 8.0, "Puis de la"),
            line(8.0, 10.0, "stratégie."),
        ];
        let segs = segments_from_lines(&lines, &opts);
        let texts: Vec<String> = segs.iter().map(Segment::verbatim).collect();
        assert_eq!(
            texts,
            [
                "Bonjour à tous. Nous parlons du budget.",
                "Puis de la stratégie."
            ]
        );
        assert_eq!(segs[1].id, 1);
        assert!(segs.iter().all(|s| s.state == SegmentState::Final));

        // No punctuation (automatic captions): cut at pauses or ~15 s,
        // never over 20 s.
        let lines: Vec<CaptionLine> = (0..20)
            .map(|i| line(i as f64 * 3.0, i as f64 * 3.0 + 3.0, "un deux trois quatre"))
            .collect();
        let segs = segments_from_lines(&lines, &opts);
        for s in &segs {
            let d = s.t1().unwrap() - s.t0().unwrap();
            assert!((5.0..=20.0).contains(&d), "{d}");
        }
        assert_eq!(
            segs.iter().map(|s| s.words.len()).sum::<usize>(),
            20 * 4,
            "no word lost"
        );

        // A pause of 1 s after 5 s closes; a long pause always does.
        let lines = vec![
            line(0.0, 3.0, "a b"),
            line(3.0, 6.0, "c d"),
            line(7.5, 9.0, "e"),
            line(13.0, 14.0, "f"),
        ];
        let segs = segments_from_lines(&lines, &opts);
        let texts: Vec<String> = segs.iter().map(Segment::verbatim).collect();
        assert_eq!(texts, ["a b c d", "e", "f"]);

        // A speaker change starts a new segment.
        let mut lines = vec![line(0.0, 1.0, "oui"), line(1.0, 2.0, "non")];
        lines[1].speaker_change = true;
        assert_eq!(segments_from_lines(&lines, &opts).len(), 2);
        assert!(segments_from_lines(&[], &opts).is_empty());
    }

    #[test]
    fn auto_fixture_segments() {
        let segs = segments_from_lines(&parse_subtitles(AUTO_VTT), &MergeOptions::default());
        let text: Vec<String> = segs.iter().map(Segment::verbatim).collect();
        assert_eq!(
            text.join(" | "),
            "bonjour à tous et bienvenue dans cette vidéo on va parler du budget de l'année prochaine et de la stratégie l'équipe & moi | on a préparé trois points d'abord les chiffres"
        );
    }
}
