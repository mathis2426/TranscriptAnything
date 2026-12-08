//! Pass 3a (doc 06, §2.2): deterministic cleaning rules, a few microseconds
//! per utterance. Conservative by design: false deletions must stay < 1 %.
//!
//! - hesitations FR/EN ("euh", "heu", "bah", "um", "uh"...);
//! - immediate repetitions ("je je pense", "on va on va"), except words
//!   that are legitimately doubled ("nous nous", "that that", "très très");
//! - voice commands "efface ça" / "scratch that" only when isolated at the
//!   start or end of the utterance (pause, punctuation or alone).

use ta_core::edit::{Edit, EditReason};
use ta_core::transcript::Word;

/// Minimum silence, in seconds, that isolates a voice command.
const COMMAND_PAUSE_S: f64 = 0.35;

const FILLERS: &[&str] = &[
    "euh", "heu", "euhm", "hum", "hm", "bah", "um", "uh", "uhm", "erm", "mh",
];

/// Voice commands that erase text (folded: lowercase, no accents).
const ERASE_COMMANDS: &[&[&str]] = &[
    &["efface", "ca"],
    &["supprime", "ca"],
    &["scratch", "that"],
    &["delete", "that"],
];

/// Words often doubled on purpose: never treated as a stutter.
const LEGIT_DOUBLES: &[&str] = &[
    "nous", "vous", "that", "had", "tres", "non", "oui", "si", "no", "yes", "bye", "very", "so",
    "really", "much", "many", "plus", "encore", "ha", "ah", "oh", "hey", "merci", "bravo", "bien",
    "vite", "allez", "hello", "ok", "okay", "chut",
];

/// Self-repair markers that justify an LLM call in meeting mode (folded).
/// "non"/"no" alone only count after the first word.
const SELF_REPAIR_MARKERS: &[&[&str]] = &[
    &["pardon"],
    &["enfin"],
    &["je", "veux", "dire"],
    &["je", "voulais", "dire"],
    &["plutot"],
    &["attends"],
    &["attendez"],
    &["efface", "ca"],
    &["supprime", "ca"],
    &["i", "mean"],
    &["i", "meant"],
    &["wait"],
    &["actually"],
    &["sorry"],
    &["scratch", "that"],
    &["delete", "that"],
    &["never", "mind"],
    &["rather"],
];

/// Lowercases, trims punctuation around the word and removes French
/// accents, so "Ça," and "ca" compare equal.
pub fn fold(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric())
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'â' | 'ä' | 'á' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' => 'i',
            'ô' | 'ö' | 'ó' => 'o',
            'ù' | 'û' | 'ü' | 'ú' => 'u',
            'ç' => 'c',
            'ÿ' => 'y',
            c => c,
        })
        .collect()
}

fn is_punct(word: &str) -> bool {
    !word.chars().any(char::is_alphanumeric)
}

fn ends_with_punct(word: &str) -> bool {
    word.ends_with(['.', ',', ';', ':', '!', '?', '…'])
}

fn is_sentence_end(word: &str) -> bool {
    is_punct(word) && word.contains(['.', '!', '?'])
}

/// "euuuh" → "euh", "hmmm" → "hm".
fn collapse_runs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

/// Whether `word` is a hesitation.
pub fn is_filler(word: &str) -> bool {
    let f = fold(word);
    !f.is_empty() && FILLERS.contains(&collapse_runs(&f).as_str())
}

/// Result of the rule pass.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RulePass {
    /// Deletions over the verbatim, sorted, non-overlapping.
    pub edits: Vec<Edit>,
    /// The utterance starts with (or is) an erase command that targets the
    /// text dictated *before* it: the dictation layer must erase its last
    /// injection (doc 06, §2.5).
    pub erase_previous: bool,
    deleted: Vec<bool>,
}

impl RulePass {
    /// Indices of the words not deleted by the rules.
    pub fn kept(&self) -> Vec<usize> {
        (0..self.deleted.len())
            .filter(|&i| !self.deleted[i])
            .collect()
    }
}

struct Ctx<'a> {
    words: &'a [Word],
    folded: Vec<String>,
    punct: Vec<bool>,
    filler: Vec<bool>,
    marks: Vec<Option<EditReason>>,
}

impl Ctx<'_> {
    fn mark(&mut self, range: std::ops::Range<usize>, reason: EditReason) {
        for m in &mut self.marks[range] {
            m.get_or_insert(reason);
        }
    }

    fn gap(&self, a: usize, b: usize) -> f64 {
        self.words[b].t0 - self.words[a].t1
    }

    /// The word before `i` separates it: punctuation, filler or a pause.
    fn isolated_before(&self, i: usize) -> bool {
        i == 0
            || self.punct[i - 1]
            || self.filler[i - 1]
            || ends_with_punct(&self.words[i - 1].text)
            || self.gap(i - 1, i) >= COMMAND_PAUSE_S
    }

    /// The word after `j` separates it.
    fn isolated_after(&self, j: usize) -> bool {
        j + 1 >= self.words.len()
            || self.punct[j + 1]
            || self.filler[j + 1]
            || ends_with_punct(&self.words[j].text)
            || self.gap(j, j + 1) >= COMMAND_PAUSE_S
    }

    fn matches(&self, idx: &[usize], phrase: &[&str]) -> bool {
        idx.len() == phrase.len() && idx.iter().zip(phrase).all(|(&i, p)| self.folded[i] == *p)
    }
}

/// Runs the deterministic rules on the verbatim words.
pub fn rule_pass(words: &[Word]) -> RulePass {
    let n = words.len();
    let folded: Vec<String> = words.iter().map(|w| fold(&w.text)).collect();
    let punct: Vec<bool> = words.iter().map(|w| is_punct(&w.text)).collect();
    let filler: Vec<bool> = words.iter().map(|w| is_filler(&w.text)).collect();
    let mut cx = Ctx {
        words,
        folded,
        punct,
        filler,
        marks: vec![None; n],
    };
    let mut erase_previous = false;

    // 1. Erase commands, isolated at the start or end of the utterance.
    let lex: Vec<usize> = (0..n).filter(|&i| !cx.punct[i] && !cx.filler[i]).collect();
    for cmd in ERASE_COMMANDS {
        let k = cmd.len();
        if lex.len() < k {
            continue;
        }
        if lex.len() == k && cx.matches(&lex, cmd) {
            // The whole utterance is the command: it erases what came before.
            cx.mark(0..n, EditReason::VoiceCommand);
            return finish(cx, true);
        }
        let tail = &lex[lex.len() - k..];
        if cx.matches(tail, cmd) && cx.isolated_before(tail[0]) {
            // "<text>. Scratch that." erases this utterance.
            cx.mark(0..n, EditReason::VoiceCommand);
            return finish(cx, false);
        }
        let head = &lex[..k];
        if cx.matches(head, cmd) && cx.isolated_after(head[k - 1]) {
            // "Efface ça, <text>" erases the previous text and keeps <text>.
            let mut end = head[k - 1] + 1;
            while end < n && cx.punct[end] {
                end += 1;
            }
            cx.mark(0..end, EditReason::VoiceCommand);
            erase_previous = true;
            break;
        }
    }

    // 2. Hesitations, with the comma that follows them.
    for i in 0..n {
        if cx.filler[i] && cx.marks[i].is_none() {
            cx.mark(i..i + 1, EditReason::Filler);
            if i + 1 < n && cx.punct[i + 1] && words[i + 1].text.contains([',', '…']) {
                cx.mark(i + 1..i + 2, EditReason::Filler);
            }
        }
    }

    // 3. Immediate repetitions of one or two words: keep the last copy.
    let rem: Vec<usize> = (0..n)
        .filter(|&i| cx.marks[i].is_none() && !cx.punct[i])
        .collect();
    let mut p = 0;
    while p < rem.len() {
        let mut step = 1;
        for size in 1..=2 {
            if p + 2 * size > rem.len() {
                break;
            }
            let first = &rem[p..p + size];
            let second = &rem[p + size..p + 2 * size];
            let same = first
                .iter()
                .zip(second)
                .all(|(&a, &b)| cx.folded[a] == cx.folded[b] && !cx.folded[a].is_empty());
            let has_digit = first
                .iter()
                .any(|&i| cx.folded[i].chars().any(|c| c.is_ascii_digit()));
            let legit = size == 1 && LEGIT_DOUBLES.contains(&cx.folded[first[0]].as_str());
            let across_sentence =
                (first[0]..=second[size - 1]).any(|i| is_sentence_end(&words[i].text));
            if same && !has_digit && !legit && !across_sentence {
                cx.mark(first[0]..second[0], EditReason::Repetition);
                step = size;
                break;
            }
        }
        p += step;
    }

    finish(cx, erase_previous)
}

fn finish(cx: Ctx<'_>, erase_previous: bool) -> RulePass {
    let mut edits = Vec::new();
    let mut i = 0;
    while i < cx.marks.len() {
        if let Some(reason) = cx.marks[i] {
            let start = i;
            while i < cx.marks.len() && cx.marks[i] == Some(reason) {
                i += 1;
            }
            edits.push(Edit::delete(start, i, reason));
        } else {
            i += 1;
        }
    }
    RulePass {
        edits,
        erase_previous,
        deleted: cx.marks.iter().map(Option::is_some).collect(),
    }
}

/// Whether the words contain a self-repair marker (doc 06, §2.2), used to
/// decide if the LLM pass is worth its latency in meeting mode.
pub fn has_self_repair_marker(words: &[&str]) -> bool {
    let folded: Vec<String> = words
        .iter()
        .filter(|w| !is_punct(w))
        .map(|w| fold(w))
        .collect();
    let lone_no = folded.iter().skip(1).any(|w| w == "non" || w == "no");
    lone_no
        || SELF_REPAIR_MARKERS.iter().any(|m| {
            folded
                .windows(m.len())
                .any(|w| w.iter().zip(m.iter()).all(|(a, b)| a == b))
        })
}

#[cfg(test)]
mod tests {
    use ta_core::edit::apply_edits;

    use super::*;

    /// Words 0.3 s long with 0.05 s gaps; `|` inserts a 0.6 s pause.
    fn words(text: &str) -> Vec<Word> {
        let mut t = 0.0;
        let mut out = Vec::new();
        for tok in text.split(' ') {
            if tok == "|" {
                t += 0.6;
                continue;
            }
            out.push(Word::new(tok, t, t + 0.3));
            t += 0.35;
        }
        out
    }

    fn clean(text: &str) -> String {
        let w = words(text);
        let pass = rule_pass(&w);
        apply_edits(&w, &pass.edits, &[]).unwrap()
    }

    #[test]
    fn fillers_are_removed_in_both_languages() {
        assert_eq!(
            clean("euh on doit push la feature"),
            "on doit push la feature"
        );
        assert_eq!(clean("so um we ship uh tomorrow"), "so we ship tomorrow");
        assert_eq!(clean("bah je sais pas heu trop"), "je sais pas trop");
        assert_eq!(clean("alors , euh , on y va"), "alors, on y va");
        assert_eq!(clean("Euuuh, on y va"), "on y va");
        assert_eq!(clean("hmmm okay"), "okay");
    }

    #[test]
    fn stutters_are_removed() {
        assert_eq!(clean("je je pense que oui"), "je pense que oui");
        assert_eq!(clean("je je je pense"), "je pense");
        assert_eq!(clean("on va on va le faire"), "on va le faire");
        assert_eq!(clean("the the meeting is over"), "the meeting is over");
        assert_eq!(clean("je euh je pense"), "je pense");
        assert_eq!(clean("Je, je pense"), "je pense");
    }

    #[test]
    fn legitimate_doubles_are_kept() {
        for text in [
            "nous nous sommes vus hier",
            "vous vous trompez",
            "I said that that was fine",
            "c'est très très bien",
            "non non et non",
            "on a vendu 4 4 fois",
            "c'est fini . fini",
        ] {
            assert_eq!(
                clean(text),
                ta_core::transcript::join_words(text.split(' ')),
                "{text}"
            );
        }
    }

    #[test]
    fn counter_examples_are_untouched() {
        for text in [
            "je ne veux pas de réunion lundi",
            "I actually enjoyed it",
            "il est plutôt content du merge",
            "on doit merger la pull request avant la deadline",
            "il faut que j'efface ça demain",
            "I told him to scratch that",
            "Benoît a validé le budget",
        ] {
            let w = words(text);
            assert!(rule_pass(&w).edits.is_empty(), "{text}");
        }
    }

    #[test]
    fn erase_command_at_the_end_erases_the_utterance() {
        let w = words("réserve la salle B . scratch that");
        let pass = rule_pass(&w);
        assert_eq!(apply_edits(&w, &pass.edits, &[]).unwrap(), "");
        assert!(!pass.erase_previous);
        assert!(
            pass.edits
                .iter()
                .all(|e| e.reason == EditReason::VoiceCommand)
        );
        // Isolated by a pause instead of punctuation.
        let w = words("réserve la salle B | efface ça");
        assert_eq!(apply_edits(&w, &rule_pass(&w).edits, &[]).unwrap(), "");
    }

    #[test]
    fn erase_command_at_the_start_targets_the_previous_text() {
        let w = words("Efface ça , réserve la salle C");
        let pass = rule_pass(&w);
        assert!(pass.erase_previous);
        assert_eq!(
            apply_edits(&w, &pass.edits, &[]).unwrap(),
            "réserve la salle C"
        );
        let w = words("scratch that");
        let pass = rule_pass(&w);
        assert!(pass.erase_previous);
        assert_eq!(pass.kept(), Vec::<usize>::new());
    }

    #[test]
    fn non_isolated_commands_are_left_to_the_llm() {
        let w = words("réserve la salle B scratch that");
        assert!(rule_pass(&w).edits.is_empty());
        let w = words("efface ça demain matin");
        assert!(rule_pass(&w).edits.is_empty());
    }

    #[test]
    fn markers_are_detected() {
        let has = |t: &str| has_self_repair_marker(&t.split(' ').collect::<Vec<_>>());
        assert!(has("rendez-vous lundi , non pardon , mardi"));
        assert!(has("send it to John I mean Paul"));
        assert!(has("on push mercredi je veux dire jeudi"));
        assert!(has("we need three no wait four"));
        assert!(has("lundi non mardi"));
        assert!(has("Plutôt jeudi"));
        assert!(!has("on doit push la feature avant la deadline"));
        assert!(!has("non je ne viens pas"));
        assert!(!has("je ne veux pas de réunion"));
    }

    #[test]
    fn rules_are_fast() {
        let text = "euh je je pense que on va on va push la feature um demain ".repeat(5);
        let w = words(text.trim());
        let start = std::time::Instant::now();
        for _ in 0..100 {
            let _ = rule_pass(&w);
        }
        // < 5 ms per utterance (doc 06), with a wide margin for debug builds.
        assert!(start.elapsed().as_millis() < 500);
    }
}
