# ta-asr — moteurs de reconnaissance vocale locaux

Implémentations de `ta_core::asr::{AsrEngine, StreamingAsr}` et `ta_core::vad::Vad`.
Aucun appel réseau pendant le traitement : les moteurs ne lisent que des fichiers
locaux déjà téléchargés (le téléchargement relève de `ta-models`).

## Features Cargo

| Feature  | Moteurs                                                        | Runtime / crate                         | Licence           |
|----------|----------------------------------------------------------------|-----------------------------------------|-------------------|
| (aucune) | modules purs : rééchantillonneur, garde anti-dérive, registre | —                                       | —                 |
| `sherpa` | Silero VAD v6, Nemotron 3.5 streaming, Parakeet TDT v3, Qwen3-ASR 0.6B | `sherpa-onnx` 2.0.3 (+ ONNX Runtime) | Apache-2.0 (ORT : MIT) |
| `kyutai` | Kyutai stt-1b-en_fr (streaming natif FR/EN)                    | `moshi` 0.6.4 + `candle` 0.9            | MIT / Apache-2.0  |
| `whisper` | Whisper large-v3-turbo (passe finale)                         | `whisper-rs` 0.16.0 (whisper.cpp vendorisé, compilé par CMake) | Unlicense (whisper.cpp : MIT) |

Le build par défaut n'embarque aucun runtime ML (CI légère). `--all-features`
compile partout sans toolkit GPU.

### sherpa-onnx

Le build script de `sherpa-onnx-sys` télécharge la bibliothèque précompilée
(`sherpa-onnx-v2.0.3-<os>-static-lib.tar.bz2`, Windows :
`win-x64-static-MT-Release`) depuis les releases GitHub de k2-fsa. Hors ligne ou
derrière un proxy, déposer l'archive dans un dossier et définir
`SHERPA_ONNX_ARCHIVE_DIR`, ou pointer `SHERPA_ONNX_LIB_DIR` vers une bibliothèque
déjà extraite. L'archive statique est CPU uniquement ; le GPU (provider `cuda`)
demande une build sherpa-onnx CUDA partagée via `SHERPA_ONNX_LIB_DIR`
(à valider).

### CUDA (Kyutai)

CUDA n'est pas une feature (elle casserait `--all-features` sans nvcc) : c'est
un cfg personnalisé.

```powershell
$env:RUSTFLAGS = "--cfg ta_cuda"
$env:CUDA_COMPUTE_CAP = "86"   # obligatoire sans GPU sur la machine de build
cargo build --release -p ta-asr --features kyutai,sherpa --example asr_lab
```

Prérequis : CUDA Toolkit 12.x (nvcc et bibliothèques d'import au build).
À l'exécution : `cublas64_12.dll`, `cublasLt64_12.dll`, `curand64_10.dll`,
`nvrtc64_120_0.dll` (+ `nvrtc-builtins`). Sur les cartes de compute capability
< 8.0, passer `--dtype f16` ou `f32` (bf16 non supporté).

`registry::KYUTAI_CUDA` dit si la build courante a Kyutai sur CUDA, et
`registry::cuda_compute_cap()` la compute capability visée par
`CUDA_COMPUTE_CAP` au build : candle ne compile le PTX que pour celle-ci, il ne
tourne donc que sur les cartes de cette génération ou plus récentes, et ses
noyaux bf16 n'existent que si elle vaut au moins 8.0. L'application de bureau
s'en sert pour choisir Kyutai (GPU) ou Nemotron (CPU) au live
(`apps/desktop/src-tauri/src/gpu.rs`).

### Whisper (whisper.cpp)

`whisper-rs-sys` compile whisper.cpp/ggml avec CMake (compilateur C/C++ et
CMake ≥ 3.14 requis). `.cargo/config.toml` impose `GGML_NATIVE=OFF` (code
x86-64 portable, socle AVX2) et le runtime MSVC statique. CPU par défaut ;
avec `--cfg ta_cuda`, les noyaux CUDA de ggml (`CMAKE_CUDA_ARCHITECTURES=86`
en CI) :

```powershell
$env:RUSTFLAGS = "--cfg ta_cuda -C target-feature=+crt-static"
$env:CUDA_COMPUTE_CAP = "86"; $env:CMAKE_CUDA_ARCHITECTURES = "86"
cargo build --release -p ta-asr --features kyutai,sherpa,whisper --example asr_lab
```

À l'exécution : `cudart64_12.dll`, `cublas64_12.dll`, `cublasLt64_12.dll` (déjà
livrées avec Kyutai). `registry::WHISPER_CUDA` dit si la build a Whisper sur
CUDA ; un placement GPU sans CUDA, ou sans carte vue par ggml, est refusé
(l'application garde alors Qwen3-ASR 0.6B / Parakeet sur CPU, avec la raison).
Langue : figée par le profil (français, anglais) ; profil mixte = détection
restreinte au français et à l'anglais par énoncé, jamais de traduction
(`whisper_text::LanguagePolicy`, doc 06 §2.7). Le glossaire et le contexte des
énoncés précédents passent en prompt initial.

## Fichiers de modèles

Disposition attendue : `$TA_MODELS_DIR/<id du catalogue>/…`.

| Id                                | Fichiers                                                              | Source |
|-----------------------------------|-----------------------------------------------------------------------|--------|
| `silero-vad-v6`                   | `silero_vad.onnx`                                                     | github.com/snakers4/silero-vad, tag v6.3 |
| `kyutai-stt-1b-en_fr`             | `config.json` (optionnel), `model.safetensors`, `tokenizer_en_fr_audio_8000.model`, `mimi-pytorch-e351c8d8@125.safetensors` | huggingface.co/kyutai/stt-1b-en_fr-candle |
| `nemotron-3.5-asr-streaming-0.6b` | `encoder/decoder/joiner(.int8).onnx`, `tokens.txt`                    | release sherpa-onnx `asr-models` |
| `parakeet-tdt-0.6b-v3`            | `encoder/decoder/joiner(.int8).onnx`, `tokens.txt`                    | release sherpa-onnx `asr-models` |
| `qwen3-asr-0.6b`                  | `conv_frontend`, `encoder`, `decoder` (`.int8.onnx`), dossier `tokenizer/` | release sherpa-onnx `asr-models` |
| `whisper-large-v3-turbo`          | `ggml-large-v3-turbo-q5_0.bin` (ou `-q8_0`, ou f16)                    | huggingface.co/ggerganov/whisper.cpp |

## Banc d'essai

```sh
cargo run --release -p ta-asr --features sherpa --example asr_lab -- \
  --engine parakeet-tdt-0.6b-v3 --wav fr.wav --mode both --out runs/
cargo run --release -p ta-asr --features sherpa --example asr_lab -- --list
```

Sorties : texte, mots (langue, confiance), RTF, latence du premier mot, JSONL
consommables par `tabench wer` / `tabench live`.

## Tests

- `cargo test -p ta-asr` : tests purs.
- `TA_MODELS_DIR=… cargo test -p ta-asr --release --all-features -- --ignored` :
  tests sur modèles réels (`TA_TEST_GPU=1` pour Kyutai sur GPU).
