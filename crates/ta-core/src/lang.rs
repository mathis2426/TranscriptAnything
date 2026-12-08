use serde::{Deserialize, Serialize};

/// A spoken language, identified by its ISO 639-1 code.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Fr,
    En,
    /// Any other ISO 639-1 code, e.g. `"de"`.
    Other(String),
}

impl Lang {
    pub fn code(&self) -> &str {
        match self {
            Lang::Fr => "fr",
            Lang::En => "en",
            Lang::Other(code) => code,
        }
    }
}

/// The user's language profile. It selects which engines run (see doc 06, §2.1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LanguageProfile {
    /// French and English mixed, including inside a sentence (code-switching).
    #[default]
    FrEnMixed,
    French,
    English,
    /// Any other language; `None` lets the engine detect it (batch only).
    Other {
        lang: Option<String>,
    },
}

impl LanguageProfile {
    /// Whether a word in `lang` is expected under this profile. Used by the
    /// anti-drift guard: an English word in a `French` profile is suspicious.
    pub fn expects(&self, lang: &Lang) -> bool {
        match self {
            LanguageProfile::FrEnMixed => matches!(lang, Lang::Fr | Lang::En),
            LanguageProfile::French => *lang == Lang::Fr,
            LanguageProfile::English => *lang == Lang::En,
            LanguageProfile::Other { lang: None } => true,
            LanguageProfile::Other { lang: Some(code) } => lang.code() == code,
        }
    }

    /// Whether this profile supports live (streaming) transcription.
    pub fn supports_live(&self) -> bool {
        !matches!(self, LanguageProfile::Other { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_expectations() {
        assert!(LanguageProfile::FrEnMixed.expects(&Lang::En));
        assert!(!LanguageProfile::French.expects(&Lang::En));
        let de = LanguageProfile::Other {
            lang: Some("de".into()),
        };
        assert!(de.expects(&Lang::Other("de".into())));
        assert!(!de.supports_live());
    }

    #[test]
    fn profile_json_shape() {
        let json = serde_json::to_string(&LanguageProfile::FrEnMixed).unwrap();
        assert_eq!(json, r#"{"kind":"fr_en_mixed"}"#);
    }
}
