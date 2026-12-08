//! Streaming recognizer: Nemotron 3.5 ASR Streaming (NeMo cache-aware
//! transducer) through the sherpa-onnx C API.
//!
//! The chunk size (80 to 1120 ms) is fixed by the exported model package
//! (`...-560ms-int8-...`): one package per latency preset. The language is
//! set per stream: locked (`fr`, `en`) or automatic.

use sherpa_onnx_sys as sys;
use ta_core::asr::{EngineInfo, Hypothesis, StreamingAsr};
use ta_core::audio::ENGINE_SAMPLE_RATE;
use ta_core::lang::Lang;
use ta_core::transcript::Word;
use ta_core::{Error, Result};

use super::{CStrings, num_threads, provider, take_json};
use crate::registry::{EngineRequest, EngineSpec, ModelFiles};
use crate::sherpa_json::SherpaResult;
use crate::words::{common_prefix, tag_lang};

/// 1.2 s of silence at 16 kHz, pushed at the end of an utterance.
const TAIL_PADDING_SAMPLES: usize = 19_200;

struct Recognizer(*const sys::OnlineRecognizer);

impl Drop for Recognizer {
    fn drop(&mut self) {
        // SAFETY: created by SherpaOnnxCreateOnlineRecognizer, destroyed once.
        unsafe { sys::SherpaOnnxDestroyOnlineRecognizer(self.0) }
    }
}

struct Stream(*const sys::OnlineStream);

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: created by SherpaOnnxCreateOnlineStream, destroyed once.
        unsafe { sys::SherpaOnnxDestroyOnlineStream(self.0) }
    }
}

/// One live stream on a sherpa-onnx online recognizer.
pub struct SherpaStreamingAsr {
    // Field order: the stream must be dropped before its recognizer.
    stream: Stream,
    recognizer: Recognizer,
    info: EngineInfo,
    language: Option<Lang>,
    /// Samples pushed in the current utterance.
    samples: u64,
    last: Vec<Word>,
}

// SAFETY: the handles are only used through `&mut self` (one thread at a
// time); sherpa-onnx objects have no thread affinity.
unsafe impl Send for SherpaStreamingAsr {}

impl SherpaStreamingAsr {
    pub fn new(spec: &EngineSpec, files: &ModelFiles, req: &EngineRequest) -> Result<Self> {
        let mut cs = CStrings::default();
        // SAFETY: all-zero is the documented "defaults" value of the C config.
        let mut config: sys::OnlineRecognizerConfig = unsafe { std::mem::zeroed() };
        config.feat_config.sample_rate = ENGINE_SAMPLE_RATE as i32;
        config.feat_config.feature_dim = 80;
        let mc = &mut config.model_config;
        mc.transducer.encoder = cs.add(&files.require_str("encoder")?)?;
        mc.transducer.decoder = cs.add(&files.require_str("decoder")?)?;
        mc.transducer.joiner = cs.add(&files.require_str("joiner")?)?;
        mc.tokens = cs.add(&files.require_str("tokens")?)?;
        mc.num_threads = num_threads(&req.options);
        mc.provider = cs.add(provider(&req.placement))?;
        mc.debug = i32::from(std::env::var_os("TA_SHERPA_DEBUG").is_some());
        config.decoding_method = cs.add("greedy_search")?;
        // Utterances are cut by Silero VAD, not by the recognizer.
        config.enable_endpoint = 0;
        // SAFETY: valid config and strings for the duration of the call.
        let ptr = unsafe { sys::SherpaOnnxCreateOnlineRecognizer(&config) };
        drop(cs);
        if ptr.is_null() {
            return Err(Error::ModelUnavailable(format!(
                "{}: sherpa-onnx could not load the model in {} (set TA_SHERPA_DEBUG=1 for details)",
                spec.id,
                files.dir.display()
            )));
        }
        let recognizer = Recognizer(ptr);
        let language = req.options.language.clone();
        let stream = new_stream(&recognizer, language.as_ref())?;
        Ok(Self {
            stream,
            recognizer,
            info: EngineInfo {
                model_id: spec.id.into(),
                languages: vec![Lang::Fr, Lang::En],
                code_switching: language.is_none(),
                streaming: true,
            },
            language,
            samples: 0,
            last: Vec::new(),
        })
    }

    fn decode_ready(&mut self) {
        // SAFETY: valid recognizer and stream.
        unsafe {
            while sys::SherpaOnnxIsOnlineStreamReady(self.recognizer.0, self.stream.0) != 0 {
                sys::SherpaOnnxDecodeOnlineStream(self.recognizer.0, self.stream.0);
            }
        }
    }

    fn current_words(&self) -> Result<Vec<Word>> {
        // SAFETY: JSON string released with its destroy function.
        let json = unsafe {
            take_json(
                sys::SherpaOnnxGetOnlineStreamResultAsJson(self.recognizer.0, self.stream.0),
                sys::SherpaOnnxDestroyOnlineStreamResultJson,
            )
        }
        .ok_or_else(|| Error::Inference("sherpa-onnx returned no result".into()))?;
        let r = SherpaResult::parse(&json)?;
        let duration = self.samples as f64 / f64::from(ENGINE_SAMPLE_RATE);
        let mut words = r.words(duration, 0.0);
        if let Some(lang) = &self.language {
            tag_lang(&mut words, lang);
        }
        Ok(words)
    }
}

fn new_stream(recognizer: &Recognizer, language: Option<&Lang>) -> Result<Stream> {
    // SAFETY: valid recognizer.
    let ptr = unsafe { sys::SherpaOnnxCreateOnlineStream(recognizer.0) };
    if ptr.is_null() {
        return Err(Error::Inference(
            "cannot create a sherpa-onnx stream".into(),
        ));
    }
    let stream = Stream(ptr);
    let mut cs = CStrings::default();
    let key = cs.add("language")?;
    let value = cs.add(language.map_or("auto", Lang::code))?;
    // SAFETY: valid stream and NUL-terminated strings (copied by the C API).
    unsafe { sys::SherpaOnnxOnlineStreamSetOption(stream.0, key, value) };
    Ok(stream)
}

impl StreamingAsr for SherpaStreamingAsr {
    fn info(&self) -> EngineInfo {
        self.info.clone()
    }

    fn push_audio(&mut self, samples: &[f32]) -> Result<Option<Hypothesis>> {
        if samples.is_empty() {
            return Ok(None);
        }
        let n = i32::try_from(samples.len())
            .map_err(|_| Error::Inference("audio block too long".into()))?;
        // SAFETY: valid stream; samples copied by the C API.
        unsafe {
            sys::SherpaOnnxOnlineStreamAcceptWaveform(
                self.stream.0,
                ENGINE_SAMPLE_RATE as i32,
                samples.as_ptr(),
                n,
            );
        }
        self.samples += samples.len() as u64;
        self.decode_ready();
        let words = self.current_words()?;
        // Only text changes are worth a revision (timings and confidences
        // of the same words are refined silently).
        if words.len() == self.last.len() && common_prefix(&words, &self.last) == words.len() {
            return Ok(None);
        }
        self.last = words.clone();
        // Greedy transducer tokens are never revised, but the last word may
        // still grow ("pu" → "push").
        Ok(Some(Hypothesis {
            stable_len: words.len().saturating_sub(1),
            words,
        }))
    }

    fn finish_utterance(&mut self) -> Result<Hypothesis> {
        // Silence so the last chunk (up to 1.12 s) is complete and decoded,
        // as in the sherpa-onnx streaming examples.
        let tail = vec![0.0f32; TAIL_PADDING_SAMPLES];
        // SAFETY: valid stream; samples copied by the C API.
        unsafe {
            sys::SherpaOnnxOnlineStreamAcceptWaveform(
                self.stream.0,
                ENGINE_SAMPLE_RATE as i32,
                tail.as_ptr(),
                TAIL_PADDING_SAMPLES as i32,
            );
            sys::SherpaOnnxOnlineStreamInputFinished(self.stream.0);
        }
        self.decode_ready();
        let words = self.current_words()?;
        self.reset_stream()?;
        Ok(Hypothesis {
            stable_len: words.len(),
            words,
        })
    }

    fn reset(&mut self) {
        // A failure keeps the old stream; the next push reports the error.
        let _ = self.reset_stream();
    }
}

impl SherpaStreamingAsr {
    /// New stream: time restarts at 0 for the next utterance.
    fn reset_stream(&mut self) -> Result<()> {
        self.stream = new_stream(&self.recognizer, self.language.as_ref())?;
        self.samples = 0;
        self.last.clear();
        Ok(())
    }
}
