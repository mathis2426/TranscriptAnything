//! ASR lab (spike S1): transcribes a WAV file with one engine, in batch mode
//! and in simulated streaming, and prints text, words (language,
//! confidence), real-time factor, first-word latency and finalization
//! latency. Optionally writes the JSONL files read by `scripts/bench`
//! (`python -m tabench wer|codeswitch|live`).
//!
//! ```text
//! asr_lab --engine kyutai-stt-1b-en_fr --model-dir C:\models\kyutai-stt-1b-en_fr --wav test.wav --placement gpu
//! asr_lab --engine parakeet-tdt-0.6b-v3 --model-dir models\parakeet --wav test.wav --profile french
//! asr_lab --engine nemotron-3.5-asr-streaming-0.6b --model-dir models\nemotron-560ms --wav test.wav \
//!         --lang auto --vad-dir models\silero-vad-v6 --out results\s1 --dataset codeswitch
//! asr_lab --list
//! ```
//!
//! Options:
//! - `--mode batch|stream|both` (default: every mode the engine has);
//! - `--placement gpu|hybrid:N|cpu|mmap` (default cpu);
//! - `--profile fr_en_mixed|french|english` (default fr_en_mixed): anti-drift
//!   guard on the batch output, and language lock of monolingual profiles;
//! - `--lang fr|en|auto`: overrides the lock of the profile;
//! - `--threads N`, `--dtype bf16|f16|f32` (Kyutai), `--chunk-ms N` (stream
//!   block size, default 160), `--glossary "word1,word2"` (Qwen3-ASR);
//! - `--vad-dir DIR`: cut the file into utterances with Silero VAD first
//!   (needs the `sherpa` feature), as the live pipeline does;
//! - `--out DIR --dataset NAME --id UTT`: writes
//!   `DIR/NAME.hyp_<engine>.jsonl` (batch), `DIR/NAME.hyp_<engine>-stream.jsonl`
//!   and `DIR/NAME.partials_<engine>.jsonl` (stream), appending one line per
//!   utterance (`--id` defaults to the WAV file name);
//! - `--report FILE`: JSON summary of the run (to send back to the team).
//!
//! `--model-dir` defaults to `$TA_MODELS_DIR/<engine>`. Engines missing from
//! the build report "not compiled in this build".

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};
use ta_asr::guard::{self, DriftGuardConfig, lang_from_code};
use ta_asr::registry::{EngineOptions, EngineRegistry, EngineRequest, spec};
use ta_asr::resample::resample;
use ta_core::asr::{AsrOptions, AsrOutput, Hypothesis};
use ta_core::audio::ENGINE_SAMPLE_RATE;
use ta_core::lang::{Lang, LanguageProfile};
use ta_core::placement::{LaunchPlacement, Placement};
use ta_core::transcript::{Word, join_words};
use ta_core::vad::{VadConfig, VadEvent};

const SR: f64 = ENGINE_SAMPLE_RATE as f64;

struct Args {
    engine: String,
    model_dir: Option<PathBuf>,
    wav: Option<PathBuf>,
    mode: Option<String>,
    placement: LaunchPlacement,
    profile: LanguageProfile,
    lang: Option<String>,
    threads: Option<u32>,
    dtype: Option<String>,
    chunk_ms: u32,
    glossary: Vec<String>,
    vad_dir: Option<PathBuf>,
    out: Option<PathBuf>,
    dataset: String,
    id: Option<String>,
    report: Option<PathBuf>,
    list: bool,
}

fn usage() -> ! {
    eprintln!(
        "usage: asr_lab --engine <id> [--model-dir DIR] --wav FILE [--mode batch|stream|both] \
         [--placement gpu|hybrid:N|cpu|mmap] [--profile fr_en_mixed|french|english] [--lang fr|en|auto] \
         [--threads N] [--dtype bf16|f16|f32] [--chunk-ms N] [--glossary a,b] [--vad-dir DIR] \
         [--out DIR] [--dataset NAME] [--id UTT] [--report FILE] | --list"
    );
    std::process::exit(2)
}

fn parse_args() -> Args {
    let mut a = Args {
        engine: String::new(),
        model_dir: None,
        wav: None,
        mode: None,
        placement: LaunchPlacement::default(),
        profile: LanguageProfile::FrEnMixed,
        lang: None,
        threads: None,
        dtype: None,
        chunk_ms: 160,
        glossary: Vec::new(),
        vad_dir: None,
        out: None,
        dataset: "lab".into(),
        id: None,
        report: None,
        list: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| usage());
        match arg.as_str() {
            "--engine" => a.engine = val(),
            "--model-dir" => a.model_dir = Some(val().into()),
            "--wav" => a.wav = Some(val().into()),
            "--mode" => a.mode = Some(val()),
            "--placement" => {
                let v = val();
                a.placement.placement = Placement::parse(&v).unwrap_or_else(|| usage());
            }
            "--profile" => {
                a.profile = match val().as_str() {
                    "fr_en_mixed" | "mixed" => LanguageProfile::FrEnMixed,
                    "french" | "fr" => LanguageProfile::French,
                    "english" | "en" => LanguageProfile::English,
                    _ => usage(),
                }
            }
            "--lang" => a.lang = Some(val()),
            "--threads" => a.threads = val().parse().ok(),
            "--dtype" => a.dtype = Some(val()),
            "--chunk-ms" => a.chunk_ms = val().parse().unwrap_or_else(|_| usage()),
            "--glossary" => {
                a.glossary = val()
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            }
            "--vad-dir" => a.vad_dir = Some(val().into()),
            "--out" => a.out = Some(val().into()),
            "--dataset" => a.dataset = val(),
            "--id" => a.id = Some(val()),
            "--report" => a.report = Some(val().into()),
            "--list" => a.list = true,
            "-h" | "--help" => usage(),
            other => {
                eprintln!("unknown argument {other}");
                usage()
            }
        }
    }
    a
}

/// Reads a WAV file as mono f32 at 16 kHz.
fn read_wav(path: &Path) -> Result<Vec<f32>, String> {
    let mut reader =
        hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = reader.spec();
    let ch = usize::from(spec.channels.max(1));
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect::<Result<_, _>>()
        }
    }
    .map_err(|e| format!("{}: {e}", path.display()))?;
    let mono: Vec<f32> = interleaved
        .chunks(ch)
        .map(|f| f.iter().sum::<f32>() / f.len() as f32)
        .collect();
    Ok(resample(&mono, spec.sample_rate, ENGINE_SAMPLE_RATE))
}

/// Utterances `[start, end)` in samples, from Silero VAD or the whole file.
fn utterances(args: &Args, samples: &[f32]) -> Result<Vec<(usize, usize)>, String> {
    let Some(dir) = &args.vad_dir else {
        return Ok(vec![(0, samples.len())]);
    };
    let req = EngineRequest::new("silero-vad-v6", dir);
    let mut vad = EngineRegistry
        .create_vad(&req, VadConfig::default())
        .map_err(|e| e.to_string())?;
    let mut events = Vec::new();
    let block = ENGINE_SAMPLE_RATE as usize / 50; // 20 ms, as the live ring buffer
    let mut i = 0;
    while i < samples.len() {
        let end = (i + block).min(samples.len());
        events.extend(vad.push(&samples[i..end]).map_err(|e| e.to_string())?);
        i = end;
    }
    events.extend(vad.flush());
    let mut out = Vec::new();
    let mut start = None;
    for e in events {
        match e {
            VadEvent::SpeechStart { t } => start = Some(t),
            VadEvent::SpeechEnd { t } => {
                let s = start.take().unwrap_or(t);
                let a = ((s * SR) as usize).min(samples.len());
                let b = ((t * SR) as usize).min(samples.len());
                if b > a {
                    out.push((a, b));
                }
            }
        }
    }
    println!("VAD: {} utterance(s)", out.len());
    for (a, b) in &out {
        println!("  [{:7.2} - {:7.2}] s", *a as f64 / SR, *b as f64 / SR);
    }
    Ok(out)
}

fn word_json(w: &Word) -> Value {
    let mut o = json!({ "text": w.text, "t0": round3(w.t0.max(0.0)), "t1": round3(w.t1.max(0.0)) });
    if let Some(c) = w.confidence {
        o["confidence"] = json!(round3(f64::from(c.clamp(0.0, 1.0))));
    }
    if let Some(l) = &w.lang {
        o["lang"] = json!(match l {
            Lang::Fr => "fr",
            Lang::En => "en",
            Lang::Other(_) => "other",
        });
    }
    o
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

fn print_words(words: &[Word]) {
    for w in words {
        let lang = w.lang.as_ref().map_or("--", Lang::code);
        let conf = w.confidence.map_or("  -  ".into(), |c| format!("{c:.3}"));
        println!(
            "  [{:7.2} - {:7.2}] {lang:>2} {conf}  {}",
            w.t0, w.t1, w.text
        );
    }
}

fn append_jsonl(path: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(f, "{value}")
}

struct Run {
    args: Args,
    samples: Vec<f32>,
    utts: Vec<(usize, usize)>,
    id: String,
    report: Value,
}

impl Run {
    fn utt_id(&self, k: usize) -> String {
        if self.utts.len() == 1 {
            self.id.clone()
        } else {
            format!("{}-{:03}", self.id, k + 1)
        }
    }

    fn request(&self) -> EngineRequest {
        let model_dir = self.args.model_dir.clone().unwrap_or_else(|| {
            std::env::var_os("TA_MODELS_DIR")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(&self.args.engine)
        });
        let mut options = EngineOptions::for_profile(&self.args.profile);
        match self.args.lang.as_deref() {
            Some("auto") => {
                options.language = None;
                options.language_hint = None;
            }
            Some(code) => options.language = Some(lang_from_code(code)),
            None => {}
        }
        options.num_threads = self.args.threads;
        options.dtype = self.args.dtype.clone();
        EngineRequest {
            model_id: self.args.engine.clone(),
            model_dir,
            placement: self.args.placement,
            options,
        }
    }

    fn batch(&mut self) -> Result<(), String> {
        let req = self.request();
        let t = Instant::now();
        let engine = EngineRegistry
            .create_batch(&req)
            .map_err(|e| e.to_string())?;
        let load_s = t.elapsed().as_secs_f64();
        println!(
            "\n== batch ({}) — loaded in {load_s:.2} s",
            engine.info().model_id
        );
        let opts = AsrOptions {
            profile: self.args.profile.clone(),
            context: None,
            glossary: self.args.glossary.clone(),
        };
        let mut compute = 0.0;
        let mut all = AsrOutput::default();
        let mut guards = Vec::new();
        for (k, &(a, b)) in self.utts.iter().enumerate() {
            let t = Instant::now();
            let out = engine
                .transcribe(&self.samples[a..b], a as f64 / SR, &opts)
                .map_err(|e| e.to_string())?;
            let dt = t.elapsed().as_secs_f64();
            compute += dt;
            let decision = guard::check(&out, &self.args.profile, &DriftGuardConfig::default());
            let text = join_words(out.words.iter().map(|w| w.text.as_str()));
            println!("[{}] {text}", self.utt_id(k));
            println!(
                "  avg confidence {:?}, detected lang {:?}, guard: {}",
                out.avg_confidence,
                out.detected_lang.as_ref().map(Lang::code),
                serde_json::to_string(&decision).unwrap_or_default()
            );
            if let Some(dir) = &self.args.out {
                let line = json!({
                    "id": self.utt_id(k),
                    "engine": self.args.engine,
                    "words": out.words.iter().map(word_json).collect::<Vec<_>>(),
                    "rtf": round3(dt / ((b - a) as f64 / SR)),
                });
                let path = dir.join(format!(
                    "{}.hyp_{}.jsonl",
                    self.args.dataset, self.args.engine
                ));
                append_jsonl(&path, &line).map_err(|e| e.to_string())?;
            }
            guards.push(json!(decision));
            all.words.extend(out.words);
        }
        println!("words:");
        print_words(&all.words);
        let duration = self.samples.len() as f64 / SR;
        let rtf = compute / duration;
        println!(
            "batch: {compute:.2} s for {duration:.2} s of audio, RTF {rtf:.3} ({:.1}x real time)",
            1.0 / rtf.max(1e-9)
        );
        self.report["batch"] = json!({
            "load_s": round3(load_s),
            "compute_s": round3(compute),
            "rtf": round3(rtf),
            "n_words": all.words.len(),
            "text": join_words(all.words.iter().map(|w| w.text.as_str())),
            "guard": guards,
        });
        Ok(())
    }

    fn stream(&mut self) -> Result<(), String> {
        let req = self.request();
        let t = Instant::now();
        let mut engine = EngineRegistry
            .create_streaming(&req)
            .map_err(|e| e.to_string())?;
        let load_s = t.elapsed().as_secs_f64();
        println!(
            "\n== stream ({}) — loaded in {load_s:.2} s, blocks of {} ms",
            engine.info().model_id,
            self.args.chunk_ms
        );
        let block =
            (u64::from(self.args.chunk_ms) * u64::from(ENGINE_SAMPLE_RATE) / 1000).max(1) as usize;
        let mut compute = 0.0;
        let mut first_word_latency = Vec::new();
        let mut finalization = Vec::new();
        let mut erased_words = 0usize;
        let mut final_words_total = 0usize;
        let mut all_words = Vec::new();
        for (k, &(a, b)) in self.utts.iter().enumerate() {
            let offset = a as f64 / SR;
            let utt = self.utt_id(k);
            let mut partials: Vec<Value> = Vec::new();
            // Simulated real-time clock (seconds since the file start): audio
            // arrives in real time, the engine adds its compute time.
            let mut clock = offset;
            let mut first: Option<f64> = None;
            let mut prev: Vec<String> = Vec::new();
            let mut i = a;
            while i < b {
                let end = (i + block).min(b);
                let t = Instant::now();
                let h = engine
                    .push_audio(&self.samples[i..end])
                    .map_err(|e| e.to_string())?;
                let dt = t.elapsed().as_secs_f64();
                compute += dt;
                clock = clock.max(end as f64 / SR) + dt;
                if let Some(h) = h {
                    if first.is_none() && !h.words.is_empty() {
                        first = Some(clock);
                        first_word_latency.push(clock - (offset + h.words[0].t0));
                    }
                    let texts: Vec<String> = h.words.iter().map(|w| w.text.clone()).collect();
                    erased_words += prev.len() - common_len(&prev, &texts);
                    partials.push(partial_json(&utt, clock, &h, false));
                    prev = texts;
                }
                i = end;
            }
            let t = Instant::now();
            let h = engine.finish_utterance().map_err(|e| e.to_string())?;
            let dt = t.elapsed().as_secs_f64();
            compute += dt;
            clock = clock.max(b as f64 / SR) + dt;
            finalization.push(clock - b as f64 / SR);
            let texts: Vec<String> = h.words.iter().map(|w| w.text.clone()).collect();
            erased_words += prev.len() - common_len(&prev, &texts);
            final_words_total += h.words.len();
            if first.is_none() && !h.words.is_empty() {
                first_word_latency.push(clock - (offset + h.words[0].t0));
            }
            partials.push(partial_json(&utt, clock, &h, true));
            println!("[{utt}] {}", join_words(texts.iter().map(String::as_str)));
            let words: Vec<Word> = h
                .words
                .into_iter()
                .map(|mut w| {
                    w.t0 += offset;
                    w.t1 += offset;
                    w
                })
                .collect();
            if let Some(dir) = &self.args.out {
                let meta = json!({
                    "type": "meta",
                    "utt": utt,
                    "speech_start_ms": round3(offset * 1000.0),
                    "speech_end_ms": round3(b as f64 / SR * 1000.0),
                    "engine": self.args.engine,
                });
                let path = dir.join(format!(
                    "{}.partials_{}.jsonl",
                    self.args.dataset, self.args.engine
                ));
                append_jsonl(&path, &meta).map_err(|e| e.to_string())?;
                for p in &partials {
                    append_jsonl(&path, p).map_err(|e| e.to_string())?;
                }
                let hyp = json!({
                    "id": utt,
                    "engine": format!("{}-stream", self.args.engine),
                    "words": words.iter().map(word_json).collect::<Vec<_>>(),
                });
                let path = dir.join(format!(
                    "{}.hyp_{}-stream.jsonl",
                    self.args.dataset, self.args.engine
                ));
                append_jsonl(&path, &hyp).map_err(|e| e.to_string())?;
            }
            all_words.extend(words);
        }
        println!("words:");
        print_words(&all_words);
        let duration = self.samples.len() as f64 / SR;
        let rtf = compute / duration;
        let mean = |v: &[f64]| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
        let fwl = mean(&first_word_latency);
        let fin = mean(&finalization);
        let erasure = erased_words as f64 / final_words_total.max(1) as f64;
        println!(
            "stream: RTF {rtf:.3}, first-word latency {}, finalization {}, erasure {:.1} %",
            fwl.map_or("n/a".into(), |x| format!("{:.0} ms", x * 1000.0)),
            fin.map_or("n/a".into(), |x| format!("{:.0} ms", x * 1000.0)),
            erasure * 100.0
        );
        self.report["stream"] = json!({
            "load_s": round3(load_s),
            "chunk_ms": self.args.chunk_ms,
            "compute_s": round3(compute),
            "rtf": round3(rtf),
            "first_word_latency_ms": fwl.map(|x| round3(x * 1000.0)),
            "finalization_ms": fin.map(|x| round3(x * 1000.0)),
            "erasure": round3(erasure),
            "text": join_words(all_words.iter().map(|w| w.text.as_str())),
        });
        Ok(())
    }
}

fn common_len(a: &[String], b: &[String]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

fn partial_json(utt: &str, clock: f64, h: &Hypothesis, last: bool) -> Value {
    let mut p = json!({
        "type": "partial",
        "utt": utt,
        "t_ms": round3(clock * 1000.0),
        "words": h.words.iter().map(|w| w.text.clone()).collect::<Vec<_>>(),
        "stable_len": h.stable_len.min(h.words.len()),
    });
    if last {
        p["final"] = json!(true);
    }
    p
}

fn main() {
    let args = parse_args();
    if args.list {
        println!(
            "{:<34} {:<8} {:<6} {:<6} {:<4} compiled",
            "engine", "runtime", "batch", "stream", "vad"
        );
        for e in EngineRegistry.engines() {
            println!(
                "{:<34} {:<8} {:<6} {:<6} {:<4} {}",
                e.id,
                e.runtime.feature(),
                e.batch,
                e.streaming,
                e.vad,
                if e.runtime.is_compiled() { "yes" } else { "no" }
            );
        }
        return;
    }
    let Some(engine_spec) = spec(&args.engine) else {
        eprintln!("unknown engine `{}` (see --list)", args.engine);
        std::process::exit(2)
    };
    let Some(wav) = args.wav.clone() else { usage() };
    let samples = match read_wav(&wav) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1)
        }
    };
    let duration = samples.len() as f64 / SR;
    println!("{}: {duration:.2} s at 16 kHz", wav.display());
    let id = args.id.clone().unwrap_or_else(|| {
        wav.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "utt".into())
    });
    let mut run = Run {
        report: json!({
            "tool": "asr_lab",
            "engine": args.engine,
            "placement": serde_json::to_value(args.placement).unwrap_or_default(),
            "profile": serde_json::to_value(&args.profile).unwrap_or_default(),
            "wav": wav.display().to_string(),
            "duration_s": round3(duration),
        }),
        utts: Vec::new(),
        samples,
        id,
        args,
    };

    let mut failed = false;
    if engine_spec.vad {
        // VAD only: print the utterances.
        run.args.vad_dir = Some(run.request().model_dir);
        match utterances(&run.args, &run.samples) {
            Ok(u) => {
                run.report["vad"] = json!(
                    u.iter()
                        .map(|(a, b)| json!([round3(*a as f64 / SR), round3(*b as f64 / SR)]))
                        .collect::<Vec<_>>()
                )
            }
            Err(e) => {
                eprintln!("error: {e}");
                failed = true;
            }
        }
    } else {
        match utterances(&run.args, &run.samples) {
            Ok(u) => run.utts = u,
            Err(e) => {
                eprintln!("error (VAD): {e}");
                std::process::exit(1)
            }
        }
        let mode = run.args.mode.clone().unwrap_or_else(|| "both".into());
        if matches!(mode.as_str(), "batch" | "both")
            && engine_spec.batch
            && let Err(e) = run.batch()
        {
            eprintln!("error (batch): {e}");
            failed = true;
        }
        if matches!(mode.as_str(), "stream" | "both")
            && engine_spec.streaming
            && let Err(e) = run.stream()
        {
            eprintln!("error (stream): {e}");
            failed = true;
        }
    }
    if let Some(path) = &run.args.report {
        let text = serde_json::to_string_pretty(&run.report).unwrap_or_default();
        if let Err(e) = fs::write(path, text) {
            eprintln!("cannot write {}: {e}", path.display());
        } else {
            println!("report written to {}", path.display());
        }
    }
    if failed {
        std::process::exit(1);
    }
}
