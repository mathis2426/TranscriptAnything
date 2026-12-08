# ta-llm — LLM local (spike S3)

Client LLM local, sidecar `llama-server`, nettoyage par éditions (ADR-014) et résumé map-reduce.
Aucun appel réseau hors de la machine : seul l'endpoint validé est contacté, sans proxy ni redirection (ADR-012).

## Modules
| Module | Rôle |
|---|---|
| `endpoint` | Politique d'endpoint : loopback seul par défaut (`127.0.0.0/8`, `::1`, `localhost`) ; option explicite `UserLocalNetwork` pour un Ollama sur le réseau local (adresses privées uniquement, jamais publiques). `http://` seulement. |
| `client` | `OpenAiCompatClient` (`ta_core::llm::LlmClient`) : `/v1/chat/completions` avec `response_format` `json_schema`, timeouts, erreurs explicites, `/health`, `/v1/models`, mesures (`usage`, `timings`). |
| `server` | `LlamaServer` : ligne de commande issue d'un plan de placement (`Gpu`, `Hybrid { gpu_layers }`, `Cpu`, `CpuMmap`, experts MoE en RAM), port libre aléatoire sur 127.0.0.1, clé d'API aléatoire, attente de `/health`, arrêt propre. Le processus est tué si l'application plante : Job Object sous Windows, `PR_SET_PDEATHSIG` sous Linux ; pas encore de mécanisme sous macOS. |
| `clean` | Passe 3a (règles déterministes) puis passe 3b (LLM, éditions de spans validées, un nouvel essai puis repli verbatim). |
| `summary` | Découpage en blocs de 10-15 min alignés sur les segments, map JSON, reduce vers `ta_core::transcript::Summary`, repli déterministe. |

Binaire `ta-fake-llama-server` : faux llama-server, utilisé par les tests et pour développer sans GPU.

## Essai sur Windows (porteur)
1. Télécharger llama.cpp depuis la page *Releases* de `ggml-org/llama.cpp` :
   - GPU NVIDIA : `llama-<tag>-bin-win-cuda-12.4-x64.zip` **et** `cudart-llama-bin-win-cuda-12.4-x64.zip` (DLL CUDA) ; décompresser les deux dans le même dossier ;
   - GPU AMD ou Intel : `llama-<tag>-bin-win-vulkan-x64.zip` ;
   - sans GPU : `llama-<tag>-bin-win-cpu-x64.zip`.
2. Télécharger un GGUF (Q4_K_M) depuis Hugging Face (`unsloth/...-GGUF`) :
   - nettoyage de dictée : `Qwen3.5-4B-Q4_K_M.gguf` (8 Go), `Qwen3.5-2B-Q4_K_M.gguf` (6 Go) ;
   - résumé : `Qwen3.5-9B-Q4_K_M.gguf` (8 Go en `gpu`, 6 Go en `hybrid:N`) ;
   - option « Qualité » : `Qwen3.6-35B-A3B-Q4_K_M.gguf` avec `--moe-cpu all` (32 Go de RAM conseillés).
3. Lancer (PowerShell, depuis la racine du dépôt) :
   ```powershell
   cargo run -p ta-llm --release --example llm_lab -- --server C:\llama\llama-server.exe --model C:\models\Qwen3.5-4B-Q4_K_M.gguf --placement gpu
   cargo run -p ta-llm --release --example llm_lab -- --server C:\llama\llama-server.exe --model C:\models\Qwen3.5-9B-Q4_K_M.gguf --placement hybrid:24
   cargo run -p ta-llm --release --example llm_lab -- --server C:\llama\llama-server.exe --model C:\models\Qwen3.6-35B-A3B-Q4_K_M.gguf --placement gpu --moe-cpu all
   cargo run -p ta-llm --release --example llm_lab -- --endpoint http://127.0.0.1:11434/v1 --model-name qwen3.5:4b
   ```
   Autres options : `--ctx N`, `--load-mode auto|none|mlock`, `--threads N`, `--runs N`, `--skip-summary`, et tout argument après `--` est transmis à llama-server (ex. `-- --flash-attn on`).
4. Le rapport affiche le temps de chargement, les lignes d'offload du journal, la justesse et la latence (p50/p90) du nettoyage de 8 énoncés de référence FR/EN, les tokens/s, puis un mini-résumé map-reduce.
