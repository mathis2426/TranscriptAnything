//! Settings of the live dictation chosen in the Dictation screen and kept
//! between launches (`live-settings.json` in the application config
//! directory): the microphone and the correction mode. Also the pieces that
//! use them and need no Tauri: the microphone fallback, the Bluetooth
//! hands-free hint, the input level meter and the correction-mode cleaner.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use ta_pipeline::{CleanInput, CleanOutput, Cleaner};

/// File in the application config directory.
pub const SETTINGS_FILE: &str = "live-settings.json";
const SETTINGS_VERSION: u32 = 1;

/// How much the dictated text is corrected (mockup: Brut / Propre /
/// Reformulé).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionMode {
    /// Word for word: no deletion, no voice command.
    Raw,
    /// Hesitations, stutters and self-repairs removed (rules, then the local
    /// LLM when it runs), punctuation from the speech engine.
    #[default]
    Clean,
    /// Sentence rewritten with the same meaning. Not available: cleaning
    /// may only delete words (ADR-014, `ta_core::edit`), a rewrite needs a
    /// new contract.
    Rewrite,
}

impl CorrectionMode {
    /// Whether this build can apply the mode.
    pub fn available(self) -> bool {
        self != CorrectionMode::Rewrite
    }

    fn to_u8(self) -> u8 {
        match self {
            CorrectionMode::Raw => 0,
            CorrectionMode::Clean => 1,
            CorrectionMode::Rewrite => 2,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            0 => CorrectionMode::Raw,
            2 => CorrectionMode::Rewrite,
            _ => CorrectionMode::Clean,
        }
    }
}

/// Message when « Reformulé » is requested.
pub const REWRITE_UNAVAILABLE: &str = "Le mode « Reformulé » n'est pas encore disponible : le nettoyage local ne fait que retirer des mots (hésitations, auto-corrections), sans jamais réécrire vos phrases.";

/// Correction mode shared by the manager and the running session: a change
/// applies to the next utterances of the current dictation too.
#[derive(Debug, Clone, Default)]
pub struct SharedCorrection(Arc<AtomicU8>);

impl SharedCorrection {
    pub fn new(mode: CorrectionMode) -> Self {
        Self(Arc::new(AtomicU8::new(mode.to_u8())))
    }
    pub fn get(&self) -> CorrectionMode {
        CorrectionMode::from_u8(self.0.load(Ordering::Relaxed))
    }
    pub fn set(&self, mode: CorrectionMode) {
        self.0.store(mode.to_u8(), Ordering::Relaxed);
    }
}

/// Applies the correction mode on top of a cleaner: « Brut » returns no
/// edit at all (and no "efface ça"), « Propre » delegates.
pub struct ModeCleaner<C> {
    mode: SharedCorrection,
    inner: C,
}

impl<C: Cleaner> ModeCleaner<C> {
    pub fn new(mode: SharedCorrection, inner: C) -> Self {
        Self { mode, inner }
    }
}

impl<C: Cleaner> Cleaner for ModeCleaner<C> {
    fn clean(&self, input: &CleanInput<'_>) -> CleanOutput {
        match self.mode.get() {
            CorrectionMode::Raw => CleanOutput::default(),
            CorrectionMode::Clean | CorrectionMode::Rewrite => self.inner.clean(input),
        }
    }
}

/// The microphone chosen by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicChoice {
    /// `ta_audio::DeviceInfo::id` (`<host>:<device>`).
    pub id: String,
    /// Name when chosen, to name it if it disappears.
    pub name: String,
}

/// Content of `live-settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveSettings {
    pub version: u32,
    /// `None`: the system default microphone.
    pub mic: Option<MicChoice>,
    pub correction: CorrectionMode,
}

impl Default for LiveSettings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            mic: None,
            correction: CorrectionMode::Clean,
        }
    }
}

impl LiveSettings {
    /// Reads the settings of `dir`; defaults when missing or unreadable.
    pub fn load(dir: Option<&Path>) -> Self {
        let mut settings: LiveSettings = dir
            .and_then(|d| crate::lab::read_json(&d.join(SETTINGS_FILE)))
            .unwrap_or_default();
        if !settings.correction.available() {
            settings.correction = CorrectionMode::Clean;
        }
        settings
    }

    pub fn save(&self, dir: Option<&Path>) -> Result<(), String> {
        let dir = dir.ok_or("dossier de configuration de l'application introuvable")?;
        crate::lab::write_json(&dir.join(SETTINGS_FILE), self)
    }
}

/// A microphone of the « Micro » list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MicrophoneInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    /// Looks like a Bluetooth headset in hands-free mode (lower quality).
    pub hands_free: bool,
}

/// Whether a device name looks like a Bluetooth headset microphone, whose
/// hands-free profile records narrow-band, compressed audio (8-16 kHz):
/// the recognition is clearly worse than with the PC's built-in mic.
pub fn looks_hands_free(name: &str) -> bool {
    let n = name.to_lowercase();
    [
        "hands-free",
        "handsfree",
        "hands free",
        "mains libres",
        "mains-libres",
        "airpods",
        "headset",
    ]
    .iter()
    .any(|k| n.contains(k))
}

/// Microphones from a device list (inputs only), the system default first.
pub fn microphones(devices: &[ta_audio::DeviceInfo]) -> Vec<MicrophoneInfo> {
    let mut mics: Vec<MicrophoneInfo> = devices
        .iter()
        .filter(|d| d.track == ta_core::audio::Track::Mic && d.capture_supported)
        .map(|d| MicrophoneInfo {
            id: d.id.clone(),
            name: d.name.clone(),
            is_default: d.is_default,
            hands_free: looks_hands_free(&d.name),
        })
        .collect();
    mics.sort_by_key(|m| !m.is_default);
    mics
}

/// Opens the chosen microphone, or the default one when it is gone.
/// Returns the source and, on fallback, a French notice.
pub fn open_with_fallback<S, E: std::fmt::Display>(
    choice: Option<&MicChoice>,
    open: impl Fn(&ta_audio::DeviceSelector) -> Result<S, E>,
) -> Result<(S, Option<String>), String> {
    let default = |notice: Option<String>| {
        open(&ta_audio::DeviceSelector::Default)
            .map(|s| (s, notice))
            .map_err(|e| format!("Aucun micro utilisable : {e}"))
    };
    let Some(choice) = choice else {
        return default(None);
    };
    match open(&ta_audio::DeviceSelector::Id(choice.id.clone())) {
        Ok(s) => Ok((s, None)),
        Err(e) => {
            eprintln!("live: microphone {:?} unavailable: {e}", choice.id);
            default(Some(format!(
                "Le micro « {} » n'est plus disponible (débranché ou éteint ?) : le micro par défaut du système est utilisé.",
                choice.name
            )))
        }
    }
}

/// Input level over the last window, in dBFS (payload of `live://level`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct AudioLevel {
    pub rms_db: f32,
    pub peak_db: f32,
}

/// Lowest level reported (digital silence).
pub const SILENCE_DB: f32 = -96.0;

fn to_db(v: f32) -> f32 {
    if v <= 0.0 {
        SILENCE_DB
    } else {
        (20.0 * v.log10()).max(SILENCE_DB)
    }
}

/// RMS / peak of the samples, one [`AudioLevel`] per `every` of audio
/// (audio time, not wall-clock time: the microphone delivers in real time).
pub struct LevelMeter {
    every: Duration,
    sum_sq: f64,
    count: usize,
    peak: f32,
}

impl LevelMeter {
    pub fn new(every: Duration) -> Self {
        Self {
            every,
            sum_sq: 0.0,
            count: 0,
            peak: 0.0,
        }
    }

    /// Adds mono samples at `sample_rate`; returns a level once per window.
    pub fn push(&mut self, samples: &[f32], sample_rate: u32) -> Option<AudioLevel> {
        for &s in samples {
            let s = if s.is_finite() { s } else { 0.0 };
            self.sum_sq += f64::from(s) * f64::from(s);
            self.peak = self.peak.max(s.abs());
        }
        self.count += samples.len();
        let window = (self.every.as_secs_f64() * f64::from(sample_rate.max(1))) as usize;
        if self.count == 0 || self.count < window {
            return None;
        }
        let rms = (self.sum_sq / self.count as f64).sqrt() as f32;
        let level = AudioLevel {
            rms_db: to_db(rms),
            peak_db: to_db(self.peak),
        };
        self.sum_sq = 0.0;
        self.count = 0;
        self.peak = 0.0;
        Some(level)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ta_core::transcript::Word;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("ta-desktop-settings-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn settings_round_trip_and_defaults() {
        let dir = tmp("roundtrip");
        // Nothing saved yet: system default mic, « Propre ».
        assert_eq!(LiveSettings::load(Some(&dir)), LiveSettings::default());
        assert_eq!(LiveSettings::load(None), LiveSettings::default());
        let chosen = LiveSettings {
            mic: Some(MicChoice {
                id: "wasapi:{0.0.1.00000000}.{abc}".into(),
                name: "Microphone (Realtek(R) Audio)".into(),
            }),
            correction: CorrectionMode::Raw,
            ..LiveSettings::default()
        };
        chosen.save(Some(&dir)).unwrap();
        assert_eq!(LiveSettings::load(Some(&dir)), chosen);
        // A broken file falls back to the defaults.
        std::fs::write(dir.join(SETTINGS_FILE), "{not json").unwrap();
        assert_eq!(LiveSettings::load(Some(&dir)), LiveSettings::default());
        // « Reformulé » saved by a future version is not applied.
        std::fs::write(dir.join(SETTINGS_FILE), r#"{"correction":"rewrite"}"#).unwrap();
        assert_eq!(
            LiveSettings::load(Some(&dir)).correction,
            CorrectionMode::Clean
        );
        assert!(LiveSettings::default().save(None).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hands_free_headsets_are_flagged() {
        for name in [
            "Casque (AirPods de Marie) Hands-Free AG Audio",
            "Headset Microphone (WH-1000XM4 Hands-Free)",
            "Micro (Écouteurs mains libres)",
            "AirPods Pro",
        ] {
            assert!(looks_hands_free(name), "{name}");
        }
        for name in [
            "Microphone (Realtek(R) Audio)",
            "Réseau de microphones (Intel®)",
        ] {
            assert!(!looks_hands_free(name), "{name}");
        }
    }

    #[test]
    fn missing_microphone_falls_back_to_the_default_with_a_notice() {
        let open = |sel: &ta_audio::DeviceSelector| match sel {
            ta_audio::DeviceSelector::Default => Ok("default"),
            ta_audio::DeviceSelector::Id(id) if id == "usb" => Ok("usb"),
            ta_audio::DeviceSelector::Id(id) => Err(format!("microphone {id:?} not found")),
        };
        assert_eq!(open_with_fallback(None, open).unwrap(), ("default", None));
        let usb = MicChoice {
            id: "usb".into(),
            name: "Micro USB".into(),
        };
        assert_eq!(open_with_fallback(Some(&usb), open).unwrap(), ("usb", None));
        let gone = MicChoice {
            id: "bt".into(),
            name: "AirPods".into(),
        };
        let (source, notice) = open_with_fallback(Some(&gone), open).unwrap();
        assert_eq!(source, "default");
        let notice = notice.unwrap();
        assert!(
            notice.contains("« AirPods »") && notice.contains("par défaut"),
            "{notice}"
        );
        // No microphone at all.
        let none = |_: &ta_audio::DeviceSelector| Err::<(), _>("no default microphone found");
        let err = open_with_fallback(Some(&gone), none).unwrap_err();
        assert!(err.starts_with("Aucun micro utilisable"), "{err}");
    }

    #[test]
    fn level_meter_reports_rms_and_peak_per_window() {
        // 100 ms at 16 kHz = 1600 samples.
        let mut m = LevelMeter::new(Duration::from_millis(100));
        assert_eq!(m.push(&[0.5; 800], 16_000), None);
        let level = m.push(&[-0.5; 800], 16_000).unwrap();
        assert!((level.rms_db - (-6.02)).abs() < 0.05, "{level:?}");
        assert!((level.peak_db - (-6.02)).abs() < 0.05, "{level:?}");
        let silent = m.push(&[0.0; 1600], 16_000).unwrap();
        assert_eq!(silent.rms_db, SILENCE_DB);
        assert_eq!(silent.peak_db, SILENCE_DB);
    }

    struct Deleting;
    impl Cleaner for Deleting {
        fn clean(&self, input: &CleanInput<'_>) -> CleanOutput {
            CleanOutput {
                edits: vec![ta_core::edit::Edit::delete(
                    0,
                    input.words.len(),
                    ta_core::edit::EditReason::Filler,
                )],
                erase_previous: true,
                ..CleanOutput::default()
            }
        }
    }

    #[test]
    fn raw_mode_returns_the_verbatim() {
        let mode = SharedCorrection::new(CorrectionMode::Raw);
        let cleaner = ModeCleaner::new(mode.clone(), Deleting);
        let words = vec![Word::new("euh", 0.0, 0.2)];
        let input = CleanInput {
            words: &words,
            context: &[],
            use_llm: true,
        };
        assert_eq!(cleaner.clean(&input), CleanOutput::default());
        // Switching applies to the next utterance of the same session.
        mode.set(CorrectionMode::Clean);
        let out = cleaner.clean(&input);
        assert_eq!(out.edits.len(), 1);
        assert!(out.erase_previous);
    }
}
