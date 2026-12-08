//! Prompt and JSON Schema of the LLM cleaning pass (pass 3b, ADR-014).
//!
//! The system prompt is constant so llama-server can reuse its KV cache
//! between utterances; everything that varies (words, glossary) goes in the
//! user message.

use serde_json::{Value, json};

/// Bilingual FR/EN system prompt with examples and counter-examples
/// (doc 06, §2.2).
pub const CLEAN_SYSTEM_PROMPT: &str = r#"Tu nettoies la transcription d'UN énoncé oral (dictée ou réunion). Le français et l'anglais y sont souvent mélangés : c'est normal et voulu.
You clean the transcript of ONE spoken utterance. French and English are often mixed on purpose.

RÈGLES / RULES
1. NE TRADUIS RIEN. Ne reformule rien, ne corrige ni la grammaire ni le style. Never translate, never rephrase.
2. Tu ne peux que SUPPRIMER des plages de mots, désignées par leurs numéros. You may only DELETE word ranges, by index.
   {"start": a, "end": b} supprime les mots a, a+1, ..., b-1 : end est EXCLU / end is EXCLUSIVE.
3. Supprime uniquement / Delete only:
   - self_repair : quand le locuteur se corrige, supprime la partie abandonnée ET le marqueur de correction, garde la version corrigée. Marqueurs / markers : « non pardon », « pardon », « je veux dire », « enfin », « plutôt », « non attends », "I mean", "no wait", "sorry", "actually".
   - filler : hésitations « euh », « heu », « bah », "um", "uh".
   - repetition : bégaiement, « je je pense » → supprime le premier « je ».
   - voice_command : « efface ça », "scratch that", et le texte qu'ils annulent.
4. Ne supprime JAMAIS un mot qui porte du sens : une négation, ou « plutôt », « enfin », "actually" employés normalement. Never delete meaningful words.
5. Dans le doute, ne supprime rien / When in doubt, delete nothing : {"edits":[]}
Réponds uniquement en JSON / Answer with JSON only.

EXEMPLES / EXAMPLES
[0]rendez-vous [1]lundi [2], [3]non [4]pardon [5], [6]mardi
→ {"edits":[{"op":"delete","span":{"start":1,"end":6},"reason":"self_repair"}]}
(résultat : « rendez-vous mardi »)
[0]send [1]it [2]to [3]John [4]I [5]mean [6]Paul
→ {"edits":[{"op":"delete","span":{"start":3,"end":6},"reason":"self_repair"}]}
(result: "send it to Paul")
[0]on [1]push [2]la [3]feature [4]mercredi [5]je [6]veux [7]dire [8]jeudi
→ {"edits":[{"op":"delete","span":{"start":4,"end":8},"reason":"self_repair"}]}
(résultat : « on push la feature jeudi »)
[0]we [1]need [2]three [3]no [4]wait [5]four [6]licenses
→ {"edits":[{"op":"delete","span":{"start":2,"end":5},"reason":"self_repair"}]}
[0]réserve [1]la [2]salle [3]B [4]scratch [5]that [6]la [7]salle [8]C
→ {"edits":[{"op":"delete","span":{"start":0,"end":6},"reason":"voice_command"}]}
[0]note [1]le [2]budget [3]efface [4]ça [5]note [6]le [7]planning
→ {"edits":[{"op":"delete","span":{"start":0,"end":5},"reason":"voice_command"}]}

CONTRE-EXEMPLES : ne rien supprimer / COUNTER-EXAMPLES: delete nothing
[0]je [1]ne [2]veux [3]pas [4]de [5]réunion [6]lundi
→ {"edits":[]}
[0]I [1]actually [2]enjoyed [3]it
→ {"edits":[]}
[0]il [1]est [2]plutôt [3]content [4]du [5]merge
→ {"edits":[]}
[0]on [1]doit [2]merger [3]la [4]pull [5]request [6]avant [7]la [8]deadline
→ {"edits":[]}
(aucune traduction / no translation)"#;

/// User message: numbered words, plus the glossary when there is one.
pub fn clean_user_message(words: &[&str], glossary: &[String]) -> String {
    let numbered: Vec<String> = words
        .iter()
        .enumerate()
        .map(|(i, w)| format!("[{i}]{w}"))
        .collect();
    let mut msg = format!(
        "Mots / Words (n = {}) :\n{}\n",
        words.len(),
        numbered.join(" ")
    );
    if !glossary.is_empty() {
        msg.push_str(&format!(
            "\nGLOSSAIRE / GLOSSARY : {}\nTu peux aussi remplacer une plage mal reconnue par un terme de ce glossaire, et seulement par lui / You may also replace a misrecognised range with a glossary term only:\n{{\"op\":\"replace\",\"span\":{{\"start\":a,\"end\":b}},\"with\":[\"<terme>\"],\"reason\":\"glossary\"}}\n",
            glossary.join(", ")
        ));
    }
    msg
}

/// Correction message sent with the retry.
pub fn retry_message(error: &str, n_words: usize) -> String {
    format!(
        "Réponse invalide / Invalid answer : {error}\nRappel : 0 <= start < end <= {n_words}, end exclu, plages sans chevauchement, aucune traduction. Réponds à nouveau en JSON / Answer again in JSON."
    )
}

/// JSON Schema of the answer, with index bounds for this utterance so the
/// constrained decoder cannot produce out-of-range spans.
pub fn clean_schema(n_words: usize, allow_replace: bool) -> Value {
    let n = n_words.max(1);
    let (ops, reasons): (Vec<&str>, Vec<&str>) = if allow_replace {
        (
            vec!["delete", "replace"],
            vec![
                "self_repair",
                "filler",
                "repetition",
                "voice_command",
                "glossary",
            ],
        )
    } else {
        (
            vec!["delete"],
            vec!["self_repair", "filler", "repetition", "voice_command"],
        )
    };
    let mut item = json!({
        "type": "object",
        "properties": {
            "op": { "type": "string", "enum": ops },
            "span": {
                "type": "object",
                "properties": {
                    "start": { "type": "integer", "minimum": 0, "maximum": n - 1 },
                    "end": { "type": "integer", "minimum": 1, "maximum": n }
                },
                "required": ["start", "end"],
                "additionalProperties": false
            },
            "reason": { "type": "string", "enum": reasons }
        },
        "required": ["op", "span", "reason"],
        "additionalProperties": false
    });
    if allow_replace {
        item["properties"]["with"] = json!({
            "type": "array",
            "items": { "type": "string" },
            "minItems": 1,
            "maxItems": 4
        });
    }
    json!({
        "type": "object",
        "properties": {
            "edits": { "type": "array", "items": item, "maxItems": 8 }
        },
        "required": ["edits"],
        "additionalProperties": false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_covers_markers_and_counter_examples() {
        for needle in [
            "non pardon",
            "je veux dire",
            "I mean",
            "scratch that",
            "efface",
            "NE TRADUIS RIEN",
            "[0]je [1]ne [2]veux [3]pas",
            "[0]I [1]actually [2]enjoyed [3]it",
        ] {
            assert!(CLEAN_SYSTEM_PROMPT.contains(needle), "{needle}");
        }
    }

    #[test]
    fn prompt_examples_are_valid_edits() {
        // Every "→ {...}" line of the prompt must parse as an edits answer.
        let mut count = 0;
        for line in CLEAN_SYSTEM_PROMPT.lines() {
            if let Some(json) = line.strip_prefix("→ ") {
                let v: Value = serde_json::from_str(json).unwrap();
                let _: Vec<ta_core::edit::Edit> =
                    serde_json::from_value(v["edits"].clone()).unwrap();
                count += 1;
            }
        }
        assert_eq!(count, 10);
    }

    #[test]
    fn user_message_numbers_words() {
        let msg = clean_user_message(&["on", "push", "ça"], &[]);
        assert!(msg.contains("[0]on [1]push [2]ça"));
        assert!(msg.contains("n = 3"));
        assert!(!msg.contains("GLOSSAIRE"));
        let msg = clean_user_message(&["cube"], &["Kubernetes".into()]);
        assert!(msg.contains("GLOSSAIRE / GLOSSARY : Kubernetes"));
    }

    #[test]
    fn schema_bounds_spans() {
        let s = clean_schema(7, false);
        let item = &s["properties"]["edits"]["items"];
        assert_eq!(
            item["properties"]["span"]["properties"]["end"]["maximum"],
            7
        );
        assert_eq!(item["properties"]["op"]["enum"], json!(["delete"]));
        assert!(item["properties"].get("with").is_none());
        let s = clean_schema(7, true);
        assert!(s["properties"]["edits"]["items"]["properties"]["with"].is_object());
    }
}
