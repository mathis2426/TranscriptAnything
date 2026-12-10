//! Whisper large-v3-turbo through whisper.cpp (`whisper-rs`, feature
//! `whisper`): batch engine of the final pass (pass 2).
//!
//! CPU build by default; on NVIDIA GPUs with `RUSTFLAGS="--cfg ta_cuda"`
//! (ggml CUDA kernels, CUDA toolkit at build time), like Kyutai. A GPU
//! placement on a build without CUDA, or a machine where ggml finds no GPU,
//! is an error (the caller falls back to a CPU engine with the reason): a
//! silent CPU fallback would be several times slower than planned.
//!
//! Language: see [`LanguagePolicy`]. In the mixed French/English profile,
//! the language of each utterance is detected among French and English only
//! (never a third language), then the utterance is decoded in it, which
//! keeps English jargon inside French sentences as written in English.

use std::sync::{Mutex, Once};

use ta_core::asr::{AsrEngine, AsrOptions, AsrOutput, EngineInfo};
use ta_core::audio::ENGINE_SAMPLE_RATE;
use ta_core::lang::Lang;
use ta_core::{Error, Result};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

use crate::guard::lang_from_code;
use crate::registry::{EngineRequest, EngineSpec, ModelFiles, WHISPER_CUDA};
use crate::whisper_text::{
    ByteToken, LanguagePolicy, byte_tokens_to_words, initial_prompt, is_hallucination,
    language_runs, padded, pick_language, split_at_pauses,
};
use crate::words::{mean_word_confidence, tag_lang};

/// Beam width on the GPU (Whisper's reference decoding); the CPU decodes
/// greedily to stay usable.
const GPU_BEAM: i32 = 5;

static LOGS: Once = Once::new();

/// Routes whisper.cpp / ggml logs to the (absent) `log` backend: they would
/// otherwise flood stderr on every utterance. `TA_WHISPER_DEBUG=1` keeps them.
fn quiet_logs() {
    if std::env::var_os("TA_WHISPER_DEBUG").is_none() {
        LOGS.call_once(whisper_rs::install_logging_hooks);
    }
}

/// Name and free/total memory (MB) of the first GPU device ggml registered,
/// or `None` when ggml has no GPU (CPU build, no NVIDIA driver, no device).
pub fn gpu_device() -> Option<(String, u64, u64)> {
    use whisper_rs::whisper_rs_sys as sys;
    // SAFETY: ggml's backend registry is initialised on first use and the
    // device handles it returns live for the whole process.
    unsafe {
        for i in 0..sys::ggml_backend_dev_count() {
            let dev = sys::ggml_backend_dev_get(i);
            if dev.is_null()
                || sys::ggml_backend_dev_type(dev)
                    != sys::ggml_backend_dev_type_GGML_BACKEND_DEVICE_TYPE_GPU
            {
                continue;
            }
            let name_ptr = sys::ggml_backend_dev_name(dev);
            let name = if name_ptr.is_null() {
                String::from("GPU")
            } else {
                std::ffi::CStr::from_ptr(name_ptr)
                    .to_string_lossy()
                    .into_owned()
            };
            let (mut free, mut total) = (0usize, 0usize);
            sys::ggml_backend_dev_memory(dev, &mut free, &mut total);
            return Some((name, (free >> 20) as u64, (total >> 20) as u64));
        }
    }
    None
}

/// Batch engine on a whisper.cpp model (ggml file).
pub struct WhisperBatch {
    ctx: WhisperContext,
    state: Mutex<WhisperState>,
    info: EngineInfo,
    policy: LanguagePolicy,
    threads: usize,
    gpu: bool,
}

impl WhisperBatch {
    pub fn new(spec: &EngineSpec, files: &ModelFiles, req: &EngineRequest) -> Result<Self> {
        quiet_logs();
        let gpu = req.placement.placement.uses_gpu();
        if gpu {
            if !WHISPER_CUDA {
                return Err(Error::Unsupported(format!(
                    "{}: this build has no CUDA (feature `whisper` + --cfg ta_cuda)",
                    spec.id
                )));
            }
            if gpu_device().is_none() {
                return Err(Error::Unsupported(format!(
                    "{}: CUDA device 0 unavailable (ggml found no GPU: NVIDIA driver missing?)",
                    spec.id
                )));
            }
        }
        let model = files.require("model")?;
        let mut params = WhisperContextParameters::default();
        params.use_gpu(gpu).flash_attn(gpu).gpu_device(0);
        let ctx = WhisperContext::new_with_params(model, params).map_err(|e| {
            Error::ModelUnavailable(format!(
                "{}: whisper.cpp could not load {} ({e})",
                spec.id,
                model.display()
            ))
        })?;
        let state = ctx
            .create_state()
            .map_err(|e| Error::Inference(format!("{}: whisper.cpp state: {e}", spec.id)))?;
        let threads = req.options.num_threads.map_or_else(
            || {
                std::thread::available_parallelism()
                    .map(|n| (n.get() / 2).clamp(1, 8))
                    .unwrap_or(2)
            },
            |n| n.max(1) as usize,
        );
        Ok(Self {
            ctx,
            state: Mutex::new(state),
            info: EngineInfo {
                model_id: spec.id.into(),
                languages: vec![Lang::Fr, Lang::En],
                // Within an utterance decoded in French, English words are
                // kept; a whole sentence in the other language is not
                // (doc 06 §2.1): partial code-switching only.
                code_switching: false,
                streaming: false,
            },
            policy: LanguagePolicy::from_options(
                req.options.language.as_ref(),
                req.options.language_hint.as_ref(),
            ),
            threads,
            gpu,
        })
    }

    /// Language to decode `samples` in (`None`: Whisper's own detection).
    fn language(&self, state: &mut WhisperState, samples: &[f32]) -> Result<Option<&'static str>> {
        match &self.policy {
            LanguagePolicy::Fixed(code) => Ok(Some(code)),
            LanguagePolicy::Auto => Ok(None),
            LanguagePolicy::Among(allowed) => {
                state
                    .pcm_to_mel(samples, self.threads)
                    .map_err(|e| Error::Inference(format!("whisper mel: {e}")))?;
                let (_, probs) = state
                    .lang_detect(0, self.threads)
                    .map_err(|e| Error::Inference(format!("whisper language detection: {e}")))?;
                Ok(pick_language(allowed, |code| {
                    let id = whisper_rs::get_lang_id(code)?;
                    probs.get(usize::try_from(id).ok()?).copied()
                }))
            }
        }
    }
}

impl WhisperBatch {
    /// Decodes one piece of audio in `language` (`None`: Whisper's own
    /// detection); token times are relative to the piece.
    fn decode(
        &self,
        state: &mut WhisperState,
        samples: &[f32],
        language: Option<&str>,
        prompt: Option<&str>,
    ) -> Result<Vec<ByteToken>> {
        let audio = padded(samples);
        let duration = samples.len() as f64 / f64::from(ENGINE_SAMPLE_RATE);
        let strategy = if self.gpu {
            SamplingStrategy::BeamSearch {
                beam_size: GPU_BEAM,
                patience: -1.0,
            }
        } else {
            SamplingStrategy::Greedy { best_of: 1 }
        };
        let mut params = FullParams::new(strategy);
        params.set_n_threads(self.threads as i32);
        params.set_language(Some(language.unwrap_or("auto")));
        params.set_translate(false);
        params.set_no_context(true);
        params.set_token_timestamps(true);
        params.set_suppress_nst(true);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_special(false);
        params.set_print_timestamps(false);
        if let Some(p) = prompt {
            params.set_initial_prompt(p);
        }
        state
            .full(params, &audio)
            .map_err(|e| Error::Inference(format!("whisper decoding: {e}")))?;

        let eot = self.ctx.token_eot();
        let mut tokens = Vec::new();
        for segment in state.as_iter() {
            let text = segment.to_str_lossy().unwrap_or_default();
            if is_hallucination(&text, segment.no_speech_probability()) {
                continue;
            }
            for i in 0..segment.n_tokens() {
                let Some(token) = segment.get_token(i) else {
                    continue;
                };
                if token.token_id() >= eot {
                    continue; // timestamps, language, task and other specials
                }
                let data = token.token_data();
                let bytes = token.to_bytes().map(<[u8]>::to_vec).unwrap_or_default();
                tokens.push(ByteToken {
                    bytes,
                    // Centiseconds; clamped to the real (unpadded) audio.
                    t0: (data.t0 as f64 / 100.0).clamp(0.0, duration),
                    t1: (data.t1 as f64 / 100.0).clamp(0.0, duration),
                    p: token.token_probability(),
                });
            }
        }
        Ok(tokens)
    }
}

impl AsrEngine for WhisperBatch {
    fn info(&self) -> EngineInfo {
        self.info.clone()
    }

    fn transcribe(&self, samples: &[f32], t0: f64, opts: &AsrOptions) -> Result<AsrOutput> {
        if samples.is_empty() {
            return Ok(AsrOutput::default());
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| Error::Inference("poisoned lock".into()))?;
        let prompt = initial_prompt(&opts.glossary, opts.context.as_deref());
        // Mixed profile: each sentence-sized piece in its own language (a
        // whole utterance in one language drops or translates a sentence in
        // the other one, doc 06 §2.7).
        // Decoding segments and their language. Mixed profile: the language
        // is detected per sentence-sized piece, and consecutive pieces of one
        // language are decoded together (the whole utterance when they all
        // agree): a whole utterance in one language drops or translates a
        // sentence in the other one (doc 06 §2.7).
        let segments: Vec<(std::ops::Range<usize>, Option<&'static str>)> = match self.policy {
            LanguagePolicy::Among(_) => {
                let pieces = split_at_pauses(samples, ENGINE_SAMPLE_RATE);
                let mut languages = Vec::with_capacity(pieces.len());
                for piece in &pieces {
                    languages.push(self.language(&mut state, &padded(&samples[piece.clone()]))?);
                }
                language_runs(&pieces, &languages)
            }
            _ => {
                let language = self.language(&mut state, &padded(samples))?;
                vec![(0..samples.len(), language)]
            }
        };
        let mut words = Vec::new();
        // Seconds of audio per detected language, for `detected_lang`.
        let mut spoken: Vec<(&'static str, usize)> = Vec::new();
        for (piece, language) in segments {
            let audio = &samples[piece.clone()];
            let tokens = self.decode(&mut state, audio, language, prompt.as_deref())?;
            let offset = t0 + piece.start as f64 / f64::from(ENGINE_SAMPLE_RATE);
            let mut piece_words = byte_tokens_to_words(&tokens, offset);
            let language =
                language.or_else(|| whisper_rs::get_lang_str(state.full_lang_id_from_state()));
            if let Some(code) = language {
                if matches!(self.policy, LanguagePolicy::Among(_)) {
                    tag_lang(&mut piece_words, &lang_from_code(code));
                }
                match spoken.iter_mut().find(|(c, _)| *c == code) {
                    Some((_, n)) => *n += piece.len(),
                    None => spoken.push((code, piece.len())),
                }
            }
            words.extend(piece_words);
        }
        let detected = spoken.iter().max_by_key(|(_, n)| *n).map(|(c, _)| *c);
        Ok(AsrOutput {
            avg_confidence: mean_word_confidence(&words),
            detected_lang: detected.map(lang_from_code),
            words,
        })
    }
}
