//! Kyutai stt-1b-en_fr (feature `kyutai`): bilingual FR/EN streaming STT
//! with a fixed 0.5 s delay, through Kyutai's official `moshi` crate on
//! candle (doc 06 §2.1, default live engine of the FR+EN profile).
//!
//! Pipeline: 16 kHz engine audio → 24 kHz ([`Resampler`]) → Mimi frames of
//! 80 ms → `moshi::asr::State::step_pcm` → word messages. Kyutai never
//! revises an emitted word: every word of a hypothesis is stable.
//!
//! Device: GPU placements use CUDA device 0, which requires a build with
//! `RUSTFLAGS="--cfg ta_cuda"` (see `README.md`); otherwise CPU.

use std::sync::Mutex;

use candle::{DType, Device, Tensor};
use moshi::asr::AsrMsg;
use moshi::streaming::StreamMask;
use ta_core::asr::{AsrEngine, AsrOptions, AsrOutput, EngineInfo, Hypothesis, StreamingAsr};
use ta_core::audio::ENGINE_SAMPLE_RATE;
use ta_core::lang::Lang;
use ta_core::transcript::Word;
use ta_core::{Error, Result};

use crate::kyutai_config::{KYUTAI_FRAME, KYUTAI_SAMPLE_RATE, KyutaiConfig};
use crate::registry::{EngineRequest, EngineSpec, ModelFiles};
use crate::resample::Resampler;
use crate::sentencepiece::SentencePieceDecoder;

fn inference(e: candle::Error) -> Error {
    Error::Inference(format!("kyutai: {e}"))
}

/// Picks the candle device for a placement.
fn device(req: &EngineRequest) -> Result<Device> {
    if !req.placement.placement.uses_gpu() {
        return Ok(Device::Cpu);
    }
    if !cfg!(ta_cuda) {
        return Err(Error::Unsupported(
            "kyutai: GPU placement requested but this build has no CUDA (rebuild with RUSTFLAGS=\"--cfg ta_cuda\" and the CUDA toolkit), use --placement cpu".into(),
        ));
    }
    Device::new_cuda(0)
        .map_err(|e| Error::Unsupported(format!("kyutai: CUDA device 0 unavailable: {e}")))
}

fn dtype(req: &EngineRequest, dev: &Device) -> Result<DType> {
    match req.options.dtype.as_deref() {
        None => Ok(dev.bf16_default_to_f32()),
        Some("bf16") => Ok(DType::BF16),
        Some("f16") => Ok(DType::F16),
        Some("f32") => Ok(DType::F32),
        Some(other) => Err(Error::Unsupported(format!(
            "kyutai: unknown dtype `{other}` (bf16, f16, f32)"
        ))),
    }
}

fn lm_config(c: &KyutaiConfig) -> moshi::lm::Config {
    let transformer = moshi::transformer::Config {
        d_model: c.dim,
        num_heads: c.num_heads,
        num_layers: c.num_layers,
        dim_feedforward: c.dim * 4,
        causal: c.causal,
        norm_first: true,
        bias_ff: false,
        bias_attn: false,
        layer_scale: None,
        context: c.context,
        max_period: c.max_period as usize,
        use_conv_block: false,
        use_conv_bias: true,
        cross_attention: None,
        gating: Some(candle_nn::Activation::Silu),
        norm: moshi::NormType::RmsNorm,
        positional_embedding: moshi::transformer::PositionalEmbedding::Rope,
        conv_layout: false,
        conv_kernel_size: 3,
        kv_repeat: 1,
        max_seq_len: 40_960,
        shared_cross_attn: false,
    };
    moshi::lm::Config {
        transformer,
        depformer: None,
        audio_vocab_size: c.card + 1,
        text_in_vocab_size: c.text_card + 1,
        text_out_vocab_size: c.text_card,
        audio_codebooks: c.n_q,
        conditioners: None,
        extra_heads: None,
    }
}

struct Model {
    state: moshi::asr::State,
    tokenizer: SentencePieceDecoder,
    config: KyutaiConfig,
    device: Device,
}

impl Model {
    fn load(files: &ModelFiles, req: &EngineRequest) -> Result<Self> {
        let config = match files.get("config") {
            Some(p) => KyutaiConfig::parse(&std::fs::read_to_string(p)?)?,
            None => KyutaiConfig::stt_1b_en_fr(),
        };
        let dev = device(req)?;
        let tokenizer = SentencePieceDecoder::from_file(files.require("tokenizer")?)?;
        let model_path = files.require("model")?;
        let lm_cfg = lm_config(&config);
        let lm = if model_path.extension().is_some_and(|e| e == "gguf") {
            let vb =
                candle_transformers::quantized_var_builder::VarBuilder::from_gguf(model_path, &dev)
                    .map_err(inference)?;
            moshi::lm::LmModel::new(&lm_cfg, moshi::nn::MaybeQuantizedVarBuilder::Quantized(vb))
        } else {
            let dt = dtype(req, &dev)?;
            // SAFETY: the weights file is memory-mapped read-only and must not
            // be modified while the model is loaded (model folder owned by the app).
            let vb =
                unsafe { candle_nn::VarBuilder::from_mmaped_safetensors(&[model_path], dt, &dev) }
                    .map_err(inference)?;
            moshi::lm::LmModel::new(&lm_cfg, moshi::nn::MaybeQuantizedVarBuilder::Real(vb))
        }
        .map_err(inference)?;
        let mimi = moshi::mimi::load(&files.require_str("mimi")?, Some(config.n_q), &dev)
            .map_err(inference)?;
        let state =
            moshi::asr::State::new(1, config.delay_steps(), 0.0, mimi, lm).map_err(inference)?;
        Ok(Self {
            state,
            tokenizer,
            config,
            device: dev,
        })
    }
}

/// Live Kyutai stream. Word times are relative to the start of the current
/// utterance (creation, `finish_utterance` or `reset`).
pub struct KyutaiStreaming {
    model: Model,
    info: EngineInfo,
    resampler: Resampler,
    /// 24 kHz samples waiting for a full Mimi frame.
    pcm: Vec<f32>,
    words: Vec<Word>,
    /// Whether the last word still waits for its end time.
    last_open: bool,
    started: bool,
}

impl KyutaiStreaming {
    pub fn new(spec: &EngineSpec, files: &ModelFiles, req: &EngineRequest) -> Result<Self> {
        Ok(Self {
            model: Model::load(files, req)?,
            info: EngineInfo {
                model_id: spec.id.into(),
                languages: vec![Lang::Fr, Lang::En],
                code_switching: true,
                streaming: true,
            },
            resampler: Resampler::new(ENGINE_SAMPLE_RATE, KYUTAI_SAMPLE_RATE),
            pcm: Vec::new(),
            words: Vec::new(),
            last_open: false,
            started: false,
        })
    }

    /// Name of the candle device (`Cpu`, `Cuda(..)`).
    pub fn device_name(&self) -> String {
        format!("{:?}", self.model.device)
    }

    fn prefix_s(&self) -> f64 {
        self.model.config.stt_config.audio_silence_prefix_seconds
    }

    /// Pushes 24 kHz audio, steps the model on every full frame. Returns
    /// whether words changed.
    fn feed_24k(&mut self, pcm: &[f32]) -> Result<bool> {
        if !self.started {
            self.started = true;
            let prefix = self.model.config.prefix_samples();
            self.pcm.extend(std::iter::repeat_n(0.0, prefix));
        }
        self.pcm.extend_from_slice(pcm);
        let mut changed = false;
        let mut used = 0;
        while self.pcm.len() - used >= KYUTAI_FRAME {
            let frame = Tensor::new(&self.pcm[used..used + KYUTAI_FRAME], &self.model.device)
                .and_then(|t| t.reshape((1, 1, KYUTAI_FRAME)))
                .map_err(inference)?;
            used += KYUTAI_FRAME;
            let msgs = self
                .model
                .state
                .step_pcm(frame, None, &StreamMask::empty(), |_, _, _| ())
                .map_err(inference)?;
            for msg in msgs {
                changed |= self.on_msg(msg);
            }
        }
        self.pcm.drain(..used);
        Ok(changed)
    }

    fn on_msg(&mut self, msg: AsrMsg) -> bool {
        let prefix = self.prefix_s();
        match msg {
            AsrMsg::Word {
                tokens, start_time, ..
            } => {
                let text = self.model.tokenizer.decode(&tokens);
                if text.is_empty() {
                    return false;
                }
                let t0 = (start_time - prefix).max(0.0);
                if self.last_open
                    && let Some(prev) = self.words.last_mut()
                {
                    prev.t1 = t0.max(prev.t0);
                }
                self.words.push(Word::new(text, t0, t0));
                self.last_open = true;
                true
            }
            AsrMsg::EndWord { stop_time, .. } => {
                if self.last_open
                    && let Some(prev) = self.words.last_mut()
                {
                    prev.t1 = (stop_time - prefix).max(prev.t0);
                    self.last_open = false;
                    return true;
                }
                false
            }
            AsrMsg::Step { .. } => false,
        }
    }

    fn hypothesis(&self) -> Hypothesis {
        Hypothesis {
            words: self.words.clone(),
            stable_len: self.words.len(),
        }
    }

    fn reset_utterance(&mut self) -> Result<()> {
        self.model.state.reset().map_err(inference)?;
        self.resampler.reset();
        self.pcm.clear();
        self.words.clear();
        self.last_open = false;
        self.started = false;
        Ok(())
    }
}

impl StreamingAsr for KyutaiStreaming {
    fn info(&self) -> EngineInfo {
        self.info.clone()
    }

    fn push_audio(&mut self, samples: &[f32]) -> Result<Option<Hypothesis>> {
        let mut pcm = Vec::with_capacity(samples.len() * 3 / 2 + 2);
        self.resampler.process(samples, &mut pcm);
        let changed = self.feed_24k(&pcm)?;
        Ok(changed.then(|| self.hypothesis()))
    }

    fn finish_utterance(&mut self) -> Result<Hypothesis> {
        let mut pcm = Vec::new();
        self.resampler.flush(&mut pcm);
        // Silence so the delayed text stream catches up with the audio.
        pcm.extend(std::iter::repeat_n(0.0, self.model.config.flush_samples()));
        self.feed_24k(&pcm)?;
        if self.last_open
            && let Some(last) = self.words.last_mut()
        {
            last.t1 = last.t1.max(last.t0 + 0.08);
        }
        let h = self.hypothesis();
        self.reset_utterance()?;
        Ok(h)
    }

    fn reset(&mut self) {
        // A failed reset leaves the state as is; the next step reports errors.
        let _ = self.reset_utterance();
    }
}

/// Batch use of Kyutai (pass 2 "Kyutai with context", files): the stream is
/// run over the whole segment.
pub struct KyutaiBatch {
    inner: Mutex<KyutaiStreaming>,
    info: EngineInfo,
}

impl KyutaiBatch {
    pub fn new(spec: &EngineSpec, files: &ModelFiles, req: &EngineRequest) -> Result<Self> {
        let s = KyutaiStreaming::new(spec, files, req)?;
        let mut info = s.info.clone();
        info.streaming = false;
        Ok(Self {
            inner: Mutex::new(s),
            info,
        })
    }
}

impl AsrEngine for KyutaiBatch {
    fn info(&self) -> EngineInfo {
        self.info.clone()
    }

    fn transcribe(&self, samples: &[f32], t0: f64, _opts: &AsrOptions) -> Result<AsrOutput> {
        let mut s = self
            .inner
            .lock()
            .map_err(|_| Error::Inference("kyutai: poisoned lock".into()))?;
        s.reset_utterance()?;
        // Bounded blocks keep the intermediate buffers small on long files.
        let mut i = 0;
        while i < samples.len() {
            let end = (i + 16_000).min(samples.len());
            s.push_audio(&samples[i..end])?;
            i = end;
        }
        let h = s.finish_utterance()?;
        let words = h
            .words
            .into_iter()
            .map(|mut w| {
                w.t0 += t0;
                w.t1 += t0;
                w
            })
            .collect();
        Ok(AsrOutput {
            words,
            detected_lang: None,
            avg_confidence: None,
        })
    }
}
