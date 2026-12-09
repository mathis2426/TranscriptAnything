//! Offline (batch) recognizers: Parakeet TDT v3 (NeMo transducer) and
//! Qwen3-ASR, through the sherpa-onnx C API.

use std::sync::Mutex;

use sherpa_onnx_sys as sys;
use ta_core::asr::{AsrEngine, AsrOptions, AsrOutput, EngineInfo};
use ta_core::audio::ENGINE_SAMPLE_RATE;
use ta_core::lang::Lang;
use ta_core::{Error, Result};

use super::{CStrings, num_threads, provider, take_json};
use crate::registry::{EngineFamily, EngineRequest, EngineSpec, ModelFiles};
use crate::sherpa_json::SherpaResult;

/// Qwen3-ASR expects a language *name* after `language ` in its prompt.
fn qwen3_language(lang: &Lang) -> Option<&'static str> {
    match lang {
        Lang::Fr => Some("French"),
        Lang::En => Some("English"),
        Lang::Other(code) => match code.as_str() {
            "de" => Some("German"),
            "es" => Some("Spanish"),
            "it" => Some("Italian"),
            "pt" => Some("Portuguese"),
            "nl" => Some("Dutch"),
            _ => None,
        },
    }
}

struct Recognizer(*const sys::OfflineRecognizer);

// SAFETY: the sherpa-onnx recognizer is an immutable model handle; streams are
// created per call and decoding is serialized by `SherpaOfflineAsr::lock`.
unsafe impl Send for Recognizer {}
// SAFETY: see above.
unsafe impl Sync for Recognizer {}

impl Drop for Recognizer {
    fn drop(&mut self) {
        // SAFETY: created by SherpaOnnxCreateOfflineRecognizer, destroyed once.
        unsafe { sys::SherpaOnnxDestroyOfflineRecognizer(self.0) }
    }
}

/// Batch engine on a sherpa-onnx offline recognizer.
pub struct SherpaOfflineAsr {
    recognizer: Recognizer,
    lock: Mutex<()>,
    info: EngineInfo,
    family: EngineFamily,
    language: Option<Lang>,
    /// Qwen3-ASR prompt language when `language` is `None`.
    language_hint: Option<Lang>,
}

impl SherpaOfflineAsr {
    pub fn new(spec: &EngineSpec, files: &ModelFiles, req: &EngineRequest) -> Result<Self> {
        let mut cs = CStrings::default();
        // SAFETY: plain-old-data C struct; all-zero is the documented "use
        // defaults" value of the C API (SHERPA_ONNX_OR).
        let mut config: sys::OfflineRecognizerConfig = unsafe { std::mem::zeroed() };
        config.feat_config.sample_rate = ENGINE_SAMPLE_RATE as i32;
        config.feat_config.feature_dim = 80;
        let mc = &mut config.model_config;
        mc.num_threads = num_threads(&req.options);
        mc.provider = cs.add(provider(&req.placement))?;
        mc.debug = i32::from(std::env::var_os("TA_SHERPA_DEBUG").is_some());
        match spec.family {
            EngineFamily::NemoTransducer => {
                mc.transducer.encoder = cs.add(&files.require_str("encoder")?)?;
                mc.transducer.decoder = cs.add(&files.require_str("decoder")?)?;
                mc.transducer.joiner = cs.add(&files.require_str("joiner")?)?;
                mc.tokens = cs.add(&files.require_str("tokens")?)?;
                mc.model_type = cs.add("nemo_transducer")?;
                config.decoding_method = cs.add("greedy_search")?;
            }
            EngineFamily::Qwen3Asr => {
                mc.qwen3_asr.conv_frontend = cs.add(&files.require_str("conv_frontend")?)?;
                mc.qwen3_asr.encoder = cs.add(&files.require_str("encoder")?)?;
                mc.qwen3_asr.decoder = cs.add(&files.require_str("decoder")?)?;
                mc.qwen3_asr.tokenizer = cs.add(&files.require_str("tokenizer")?)?;
                mc.tokens = cs.add("")?;
            }
            other => {
                return Err(Error::Unsupported(format!(
                    "{other:?} is not an offline sherpa-onnx family"
                )));
            }
        }
        // SAFETY: `config` and the strings in `cs` are valid for the call; the
        // C API copies what it keeps.
        let ptr = unsafe { sys::SherpaOnnxCreateOfflineRecognizer(&config) };
        drop(cs);
        if ptr.is_null() {
            return Err(Error::ModelUnavailable(format!(
                "{}: sherpa-onnx could not load the model in {} (set TA_SHERPA_DEBUG=1 for details)",
                spec.id,
                files.dir.display()
            )));
        }
        let (languages, code_switching) = match spec.family {
            EngineFamily::Qwen3Asr => (vec![Lang::Fr, Lang::En], true),
            _ => (vec![Lang::Fr, Lang::En], false),
        };
        Ok(Self {
            recognizer: Recognizer(ptr),
            lock: Mutex::new(()),
            info: EngineInfo {
                model_id: spec.id.into(),
                languages,
                code_switching,
                streaming: false,
            },
            family: spec.family,
            language: req.options.language.clone(),
            language_hint: req.options.language_hint.clone(),
        })
    }

    fn decode(&self, samples: &[f32], opts: &AsrOptions) -> Result<SherpaResult> {
        let n = i32::try_from(samples.len())
            .map_err(|_| Error::Inference("segment too long for sherpa-onnx".into()))?;
        let _guard = self
            .lock
            .lock()
            .map_err(|_| Error::Inference("poisoned lock".into()))?;
        // SAFETY: valid recognizer; the stream is destroyed below.
        let stream = unsafe { sys::SherpaOnnxCreateOfflineStream(self.recognizer.0) };
        if stream.is_null() {
            return Err(Error::Inference(
                "cannot create a sherpa-onnx stream".into(),
            ));
        }
        let mut cs = CStrings::default();
        let result = (|| {
            if self.family == EngineFamily::Qwen3Asr {
                let lang = self
                    .language
                    .as_ref()
                    .or(self.language_hint.as_ref())
                    .and_then(qwen3_language);
                if let Some(l) = lang {
                    set_option(stream, &mut cs, "language", l)?;
                }
                let hotwords: Vec<&str> = opts
                    .glossary
                    .iter()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty() && !s.contains(','))
                    .collect();
                if !hotwords.is_empty() {
                    set_option(stream, &mut cs, "hotwords", &hotwords.join(","))?;
                }
            }
            // SAFETY: valid stream; `samples` outlives the call (copied by the C API).
            unsafe {
                sys::SherpaOnnxAcceptWaveformOffline(
                    stream,
                    ENGINE_SAMPLE_RATE as i32,
                    samples.as_ptr(),
                    n,
                );
                sys::SherpaOnnxDecodeOfflineStream(self.recognizer.0, stream);
            }
            // SAFETY: JSON string released with its destroy function.
            let json = unsafe {
                take_json(
                    sys::SherpaOnnxGetOfflineStreamResultAsJson(stream),
                    sys::SherpaOnnxDestroyOfflineStreamResultJson,
                )
            }
            .ok_or_else(|| Error::Inference("sherpa-onnx returned no result".into()))?;
            SherpaResult::parse(&json)
        })();
        // SAFETY: created above, destroyed once.
        unsafe { sys::SherpaOnnxDestroyOfflineStream(stream) };
        result
    }
}

fn set_option(
    stream: *const sys::OfflineStream,
    cs: &mut CStrings,
    key: &str,
    value: &str,
) -> Result<()> {
    let k = cs.add(key)?;
    let v = cs.add(value)?;
    // SAFETY: valid stream and NUL-terminated strings (copied by the C API).
    unsafe { sys::SherpaOnnxOfflineStreamSetOption(stream, k, v) };
    Ok(())
}

impl AsrEngine for SherpaOfflineAsr {
    fn info(&self) -> EngineInfo {
        self.info.clone()
    }

    fn transcribe(&self, samples: &[f32], t0: f64, opts: &AsrOptions) -> Result<AsrOutput> {
        if samples.is_empty() {
            return Ok(AsrOutput::default());
        }
        let r = self.decode(samples, opts)?;
        let duration = samples.len() as f64 / f64::from(ENGINE_SAMPLE_RATE);
        // No per-word language: Parakeet reports none, Qwen3-ASR's language
        // prefix is stripped by sherpa-onnx. The guard falls back to its
        // lexical heuristic.
        let words = r.words(duration, t0);
        Ok(AsrOutput {
            avg_confidence: r.avg_confidence(),
            detected_lang: r.detected_lang(),
            words,
        })
    }
}
