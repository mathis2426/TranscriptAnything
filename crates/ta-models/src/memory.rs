//! Memory planner: VRAM → RAM → SSD cascade (doc 07 §1 and §4, ADR-017).
//!
//! Pure functions, no I/O: given a [`MemoryBudget`] (usually built from
//! [`HardwareInfo`]) and the models requested for each [`PlanRole`], decide
//! where each model goes ([`PlannedPlacement`]) and explain the trade-offs in French.
//!
//! Rules:
//! - **Budget**: free VRAM minus a safety margin of 10 % of the total, at least
//!   500 MB (Windows desktop, display); **total** RAM minus a system reserve of
//!   25 % of the total, at least 3 GB ([`ram_reserve_mb`]). The RAM budget does
//!   not follow the instantaneous free RAM (unstable, and pessimistic on 8 GB
//!   machines); when the free RAM is short for a configuration, the
//!   calibration warns instead ([`MemoryBudget::ram_shortfall_mb`]).
//! - **Priorities**: live STT > LLM cleaning > final-pass STT > LLM summary.
//!   Higher priorities are placed first and get the VRAM.
//! - **Phases**: during the meeting ([`Phase::Live`]) only the live models are
//!   loaded; afterwards ([`Phase::PostMeeting`]) they are unloaded and the
//!   summary LLM gets the whole budget.
//! - **Cascade**: whole model on the GPU, else partial offload for LLMs
//!   ([`PlannedPlacement::Hybrid`]: dense = layers split, MoE = experts in RAM), else
//!   CPU/RAM, else memory-mapped from the SSD — the latter only after the
//!   meeting, never for the live.
//!
//! Every estimate is indicative until measured (spike S3, first load).

use serde::{Deserialize, Serialize};

use crate::catalog::Role;
use crate::hardware::{Backend, ComputeCapability, HardwareInfo};

/// Minimum VRAM kept free for the OS and the display.
pub const VRAM_MARGIN_MIN_MB: u64 = 500;
/// VRAM kept free, in percent of the total.
pub const VRAM_MARGIN_PERCENT: u64 = 10;
/// Minimum RAM reserved for the system and the other applications.
///
/// Windows 10/11 alone commits ≈ 2-3 GB at idle; the app itself (WebView2,
/// audio buffers) takes a few hundred MB; and the meeting runs alongside a
/// browser or a video-call client (≈ 1 GB). 3 GB is the floor that keeps an
/// 8 GB PC usable (5 GB left for the models).
pub const RAM_RESERVE_MIN_MB: u64 = 3 * 1024;
/// RAM reserved for the system, in percent of the total: the other
/// applications grow with the machine (16 GB → 4 GB, 32 GB → 8 GB reserved).
pub const RAM_RESERVE_PERCENT: u64 = 25;
/// Free RAM kept on top of the models' needs before warning that the
/// configuration may push the system into swapping.
pub const RAM_FREE_HEADROOM_MB: u64 = 512;
/// Share of a MoE model's weights held by the experts (indicative: ≈ 90-95 %
/// for Qwen3 30B/35B-A3B; the lower bound keeps the GPU estimate safe).
pub const MOE_EXPERT_SHARE_PERCENT: u64 = 90;

/// VRAM safety margin for a GPU with `total_mb` of VRAM.
pub fn vram_margin_mb(total_mb: u64) -> u64 {
    (total_mb * VRAM_MARGIN_PERCENT / 100).max(VRAM_MARGIN_MIN_MB)
}

/// RAM reserved for the system on a machine with `total_mb` of RAM.
pub fn ram_reserve_mb(total_mb: u64) -> u64 {
    (total_mb * RAM_RESERVE_PERCENT / 100).max(RAM_RESERVE_MIN_MB)
}

/// Memory usable by the models, margins already deducted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryBudget {
    pub vram_mb: u64,
    /// Total RAM minus the system reserve.
    pub ram_mb: u64,
    /// GPU backends available (empty without usable GPU).
    pub gpu_backends: Vec<Backend>,
    /// GPU memory is carved out of system RAM (Apple Silicon).
    pub unified_memory: bool,
    /// RAM free when the hardware was probed (`null` for explicit budgets):
    /// only used to warn, never to shrink the budget.
    #[serde(default)]
    pub ram_available_mb: Option<u64>,
    /// CUDA compute capability of the GPU, when known (NVML).
    #[serde(default)]
    pub gpu_compute_capability: Option<ComputeCapability>,
}

impl MemoryBudget {
    /// Budget of the primary GPU and of the total RAM minus the reserve.
    pub fn from_hardware(hw: &HardwareInfo) -> Self {
        let ram_mb = hw
            .ram_total_mb
            .saturating_sub(ram_reserve_mb(hw.ram_total_mb));
        // Detection failure reports 0 MB of RAM: nothing to compare against.
        let ram_available_mb = (hw.ram_total_mb > 0).then_some(hw.ram_available_mb);
        let budget = match hw.primary_gpu() {
            Some(gpu) => {
                let free = gpu
                    .vram_free_mb
                    .unwrap_or(gpu.vram_total_mb)
                    .min(gpu.vram_total_mb);
                MemoryBudget {
                    vram_mb: free.saturating_sub(vram_margin_mb(gpu.vram_total_mb)),
                    ram_mb,
                    gpu_backends: gpu.backends.clone(),
                    unified_memory: gpu.unified_memory,
                    ram_available_mb: None,
                    gpu_compute_capability: gpu.compute_capability,
                }
            }
            None => MemoryBudget::cpu_only(ram_mb),
        };
        MemoryBudget {
            ram_available_mb,
            ..budget
        }
    }

    /// Explicit budget without GPU.
    pub fn cpu_only(ram_mb: u64) -> Self {
        MemoryBudget {
            vram_mb: 0,
            ram_mb,
            gpu_backends: Vec::new(),
            unified_memory: false,
            ram_available_mb: None,
            gpu_compute_capability: None,
        }
    }

    /// Explicit budget with a discrete GPU (margins already deducted).
    pub fn with_gpu(vram_mb: u64, ram_mb: u64, gpu_backends: Vec<Backend>) -> Self {
        MemoryBudget {
            vram_mb,
            ram_mb,
            gpu_backends,
            unified_memory: false,
            ram_available_mb: None,
            gpu_compute_capability: None,
        }
    }

    /// Whether anything can be offloaded to a GPU.
    pub fn has_gpu(&self) -> bool {
        self.vram_mb > 0 && !self.gpu_backends.is_empty()
    }

    /// Whether the GPU runs bf16 natively; `false` only when the compute
    /// capability is known to be too old (unknown = assume yes).
    pub fn gpu_supports_bf16(&self) -> bool {
        self.gpu_compute_capability
            .is_none_or(ComputeCapability::supports_bf16)
    }

    /// Free RAM missing right now to load `needed_mb` of models while
    /// keeping [`RAM_FREE_HEADROOM_MB`] free; `None` when enough is free or
    /// the free RAM is unknown.
    pub fn ram_shortfall_mb(&self, needed_mb: u64) -> Option<u64> {
        let available = self.ram_available_mb?;
        let wanted = needed_mb + RAM_FREE_HEADROOM_MB;
        (needed_mb > 0 && wanted > available).then(|| wanted - available)
    }
}

/// When the models are loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// During the meeting: live STT, cleaning, final pass.
    Live,
    /// After the meeting: live models unloaded, summary LLM loaded.
    PostMeeting,
}

impl Phase {
    /// French label.
    pub fn label(self) -> &'static str {
        match self {
            Phase::Live => "Pendant la réunion",
            Phase::PostMeeting => "Après la réunion",
        }
    }
}

/// Planned role, in **priority order** (the `Ord` derive follows it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanRole {
    /// Live provisional STT (catalog role `live_pass1`).
    LiveStt,
    /// Live LLM cleaning (`cleaning`).
    Cleaning,
    /// Final-pass STT on finished utterances (`final_pass2`).
    FinalStt,
    /// Post-meeting LLM summary (`summary`).
    Summary,
}

impl PlanRole {
    /// Every role, highest priority first.
    pub const ALL: [PlanRole; 4] = [
        PlanRole::LiveStt,
        PlanRole::Cleaning,
        PlanRole::FinalStt,
        PlanRole::Summary,
    ];

    /// Phase in which the role's model is loaded.
    pub fn phase(self) -> Phase {
        match self {
            PlanRole::Summary => Phase::PostMeeting,
            _ => Phase::Live,
        }
    }

    /// Matching catalog role.
    pub fn catalog_role(self) -> Role {
        match self {
            PlanRole::LiveStt => Role::LivePass1,
            PlanRole::Cleaning => Role::Cleaning,
            PlanRole::FinalStt => Role::FinalPass2,
            PlanRole::Summary => Role::Summary,
        }
    }

    /// French label.
    pub fn label(self) -> &'static str {
        match self {
            PlanRole::LiveStt => "Transcription en direct",
            PlanRole::Cleaning => "Nettoyage (LLM)",
            PlanRole::FinalStt => "Transcription finale",
            PlanRole::Summary => "Résumé (LLM)",
        }
    }
}

/// Indicative memory footprint of a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEstimate {
    /// Weights (file size).
    pub weights_mb: u64,
    /// Runtime buffers: KV cache, compute buffers, audio state.
    pub overhead_mb: u64,
    /// Transformer layers; `Some` enables partial GPU offload (llama.cpp).
    pub n_layers: Option<u32>,
    /// Mixture of experts: experts can stay in RAM.
    pub moe: bool,
}

impl MemoryEstimate {
    /// Speech model, loaded as a whole: weights + 25 % + 200 MB.
    pub fn stt(weights_mb: u64) -> Self {
        MemoryEstimate {
            weights_mb,
            overhead_mb: weights_mb / 4 + 200,
            n_layers: None,
            moe: false,
        }
    }

    /// LLM (GGUF, llama.cpp): weights + 10 % + 400 MB (KV cache for a
    /// few thousand tokens and compute buffers).
    pub fn llm(weights_mb: u64, n_layers: Option<u32>, moe: bool) -> Self {
        MemoryEstimate {
            weights_mb,
            overhead_mb: weights_mb / 10 + 400,
            n_layers: n_layers.filter(|&n| n > 0),
            moe,
        }
    }

    /// Whole footprint.
    pub fn total_mb(&self) -> u64 {
        self.weights_mb + self.overhead_mb
    }
}

/// A model the user (or a configuration) wants loaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRequest {
    pub id: String,
    /// Display name used in the warnings.
    pub name: String,
    pub role: PlanRole,
    pub estimate: MemoryEstimate,
    /// GPU backends the runtime supports for this model.
    pub gpu_backends: Vec<Backend>,
    /// Fast enough on CPU for its role.
    pub cpu_friendly: bool,
    /// The runtime can memory-map the weights from disk (llama.cpp GGUF).
    pub mmap: bool,
}

/// Where the planner decided a model runs. Richer than the launch contract
/// [`ta_core::placement::Placement`]: it can report [`PlannedPlacement::DoesNotFit`]
/// and carries the MoE expert offload. Convert with [`PlannedPlacement::to_launch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlannedPlacement {
    /// Entirely in VRAM.
    Gpu,
    /// Split: `gpu_layers` layers offloaded (llama.cpp `-ngl`); for a MoE,
    /// the experts of `cpu_moe_layers` layers stay in RAM (`--n-cpu-moe`).
    Hybrid {
        gpu_layers: u32,
        cpu_moe_layers: u32,
    },
    /// Entirely in RAM, computed on the CPU.
    Cpu,
    /// Weights read from disk on demand (`mmap`): post-meeting only.
    CpuMmap,
    /// Does not fit anywhere: reported, never hidden.
    DoesNotFit,
}

impl PlannedPlacement {
    /// The launch decision for the engine, or `None` when the model does not fit.
    pub fn to_launch(self) -> Option<ta_core::placement::LaunchPlacement> {
        use ta_core::placement::{LaunchPlacement, MoeOffload, Placement};
        let launch = |placement, moe| Some(LaunchPlacement { placement, moe });
        match self {
            PlannedPlacement::Gpu => launch(Placement::Gpu, MoeOffload::None),
            PlannedPlacement::Hybrid {
                gpu_layers,
                cpu_moe_layers,
            } => {
                let moe = if cpu_moe_layers == 0 {
                    MoeOffload::None
                } else {
                    MoeOffload::FirstLayers(cpu_moe_layers)
                };
                launch(Placement::Hybrid { gpu_layers }, moe)
            }
            PlannedPlacement::Cpu => launch(Placement::Cpu, MoeOffload::None),
            PlannedPlacement::CpuMmap => launch(Placement::CpuMmap, MoeOffload::None),
            PlannedPlacement::DoesNotFit => None,
        }
    }

    /// Short French label.
    pub fn label(self) -> String {
        match self {
            PlannedPlacement::Gpu => "GPU".to_owned(),
            PlannedPlacement::Hybrid {
                gpu_layers,
                cpu_moe_layers: 0,
            } => format!("GPU + RAM ({gpu_layers} couches GPU)"),
            PlannedPlacement::Hybrid { cpu_moe_layers, .. } => {
                format!("GPU + experts en RAM ({cpu_moe_layers} couches)")
            }
            PlannedPlacement::Cpu => "Processeur (RAM)".to_owned(),
            PlannedPlacement::CpuMmap => "Disque (mmap)".to_owned(),
            PlannedPlacement::DoesNotFit => "Ne tient pas".to_owned(),
        }
    }
}

/// Decision for one model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelPlacement {
    pub id: String,
    pub name: String,
    pub role: PlanRole,
    pub placement: PlannedPlacement,
    pub vram_mb: u64,
    pub ram_mb: u64,
    /// A GPU backend of the machine can run this model.
    pub gpu_compatible: bool,
    pub cpu_friendly: bool,
    /// French, user-facing.
    pub warnings: Vec<String>,
}

/// PlannedPlacement of the models of one phase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacementPlan {
    pub phase: Phase,
    pub vram_budget_mb: u64,
    pub ram_budget_mb: u64,
    /// Highest priority first.
    pub models: Vec<ModelPlacement>,
}

impl PlacementPlan {
    pub fn vram_used_mb(&self) -> u64 {
        self.models.iter().map(|m| m.vram_mb).sum()
    }

    pub fn ram_used_mb(&self) -> u64 {
        self.models.iter().map(|m| m.ram_mb).sum()
    }

    /// Every model got a placement.
    pub fn all_fit(&self) -> bool {
        self.models
            .iter()
            .all(|m| m.placement != PlannedPlacement::DoesNotFit)
    }

    pub fn get(&self, role: PlanRole) -> Option<&ModelPlacement> {
        self.models.iter().find(|m| m.role == role)
    }

    pub fn warnings(&self) -> impl Iterator<Item = &str> {
        self.models
            .iter()
            .flat_map(|m| m.warnings.iter().map(String::as_str))
    }
}

/// Plans of both phases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhasedPlan {
    pub live: PlacementPlan,
    pub post_meeting: PlacementPlan,
}

impl PhasedPlan {
    pub fn get(&self, role: PlanRole) -> Option<&ModelPlacement> {
        match role.phase() {
            Phase::Live => self.live.get(role),
            Phase::PostMeeting => self.post_meeting.get(role),
        }
    }

    pub fn phase(&self, phase: Phase) -> &PlacementPlan {
        match phase {
            Phase::Live => &self.live,
            Phase::PostMeeting => &self.post_meeting,
        }
    }

    pub fn peak_vram_mb(&self) -> u64 {
        self.live
            .vram_used_mb()
            .max(self.post_meeting.vram_used_mb())
    }

    pub fn peak_ram_mb(&self) -> u64 {
        self.live.ram_used_mb().max(self.post_meeting.ram_used_mb())
    }

    pub fn all_fit(&self) -> bool {
        self.live.all_fit() && self.post_meeting.all_fit()
    }

    pub fn warnings(&self) -> impl Iterator<Item = &str> {
        self.live.warnings().chain(self.post_meeting.warnings())
    }
}

/// Plans both phases.
pub fn plan(budget: &MemoryBudget, requests: &[ModelRequest]) -> PhasedPlan {
    PhasedPlan {
        live: plan_phase(budget, requests, Phase::Live),
        post_meeting: plan_phase(budget, requests, Phase::PostMeeting),
    }
}

/// Plans the models of `phase` (the others are ignored: they are unloaded).
pub fn plan_phase(budget: &MemoryBudget, requests: &[ModelRequest], phase: Phase) -> PlacementPlan {
    let mut active: Vec<&ModelRequest> = requests
        .iter()
        .filter(|r| r.role.phase() == phase)
        .collect();
    active.sort_by_key(|r| r.role);
    let mut vram_left = budget.vram_mb;
    let mut ram_left = budget.ram_mb;
    let models = active
        .into_iter()
        .map(|request| {
            let placed = place(budget, request, vram_left, ram_left);
            vram_left = vram_left.saturating_sub(placed.vram_mb);
            ram_left = ram_left.saturating_sub(placed.ram_mb);
            placed
        })
        .collect();
    PlacementPlan {
        phase,
        vram_budget_mb: budget.vram_mb,
        ram_budget_mb: budget.ram_mb,
        models,
    }
}

fn place(
    budget: &MemoryBudget,
    request: &ModelRequest,
    vram_left: u64,
    ram_left: u64,
) -> ModelPlacement {
    let est = &request.estimate;
    let total = est.total_mb();
    let gpu_compatible = budget.has_gpu()
        && request
            .gpu_backends
            .iter()
            .any(|b| budget.gpu_backends.contains(b));
    let unified = budget.unified_memory;
    let post_meeting = request.role.phase() == Phase::PostMeeting;

    let (placement, vram_mb, ram_mb) =
        if gpu_compatible && total <= vram_left && (!unified || total <= ram_left) {
            (
                PlannedPlacement::Gpu,
                total,
                if unified { total } else { 0 },
            )
        } else if let Some(split) = gpu_compatible
            .then(|| hybrid(est, vram_left, ram_left))
            .flatten()
            .filter(|_| !unified)
        {
            split
        } else if total <= ram_left {
            (PlannedPlacement::Cpu, 0, total)
        } else if request.mmap && post_meeting && est.overhead_mb <= ram_left {
            (PlannedPlacement::CpuMmap, 0, est.overhead_mb)
        } else {
            (PlannedPlacement::DoesNotFit, 0, 0)
        };

    let warnings = warnings_for(
        budget,
        request,
        placement,
        gpu_compatible,
        vram_left,
        ram_left,
    );
    ModelPlacement {
        id: request.id.clone(),
        name: request.name.clone(),
        role: request.role,
        placement,
        vram_mb,
        ram_mb,
        gpu_compatible,
        cpu_friendly: request.cpu_friendly,
        warnings,
    }
}

/// Partial offload of a layered model: `(placement, vram, ram)`.
///
/// The runtime overhead (KV cache, buffers) is counted on the GPU side, which
/// keeps the VRAM estimate conservative.
fn hybrid(
    est: &MemoryEstimate,
    vram_left: u64,
    ram_left: u64,
) -> Option<(PlannedPlacement, u64, u64)> {
    let n = est.n_layers?;
    let layers = u64::from(n);
    if est.moe {
        let experts = est.weights_mb * MOE_EXPERT_SHARE_PERCENT / 100;
        let shared = est.weights_mb - experts + est.overhead_mb;
        if shared < vram_left {
            // Shared layers (attention, embeddings) on the GPU; as many
            // layers' experts as possible too, the rest in RAM.
            let per_layer = experts.div_ceil(layers).max(1);
            let experts_on_gpu = ((vram_left - shared) / per_layer).min(layers - 1);
            let cpu_moe = layers - experts_on_gpu;
            let ram = (cpu_moe * per_layer).min(experts);
            if ram > ram_left {
                return None;
            }
            let vram = shared + experts.saturating_sub(ram);
            let cpu_moe_layers = u32::try_from(cpu_moe).unwrap_or(n);
            return Some((
                PlannedPlacement::Hybrid {
                    gpu_layers: n,
                    cpu_moe_layers,
                },
                vram,
                ram,
            ));
        }
    }
    // Dense split (also a MoE whose shared part does not fit).
    let per_layer = est.weights_mb.div_ceil(layers).max(1);
    if vram_left <= est.overhead_mb {
        return None;
    }
    let gpu = ((vram_left - est.overhead_mb) / per_layer).min(layers - 1);
    if gpu == 0 {
        return None;
    }
    let on_gpu = (gpu * per_layer).min(est.weights_mb);
    let ram = est.weights_mb - on_gpu;
    if ram > ram_left {
        return None;
    }
    let gpu_layers = u32::try_from(gpu).unwrap_or(n);
    Some((
        PlannedPlacement::Hybrid {
            gpu_layers,
            cpu_moe_layers: 0,
        },
        est.overhead_mb + on_gpu,
        ram,
    ))
}

/// `1536` → `"1,5 Go"`.
pub fn format_gb(mb: u64) -> String {
    format!("{:.1} Go", mb as f64 / 1024.0).replace('.', ",")
}

fn warnings_for(
    budget: &MemoryBudget,
    request: &ModelRequest,
    placement: PlannedPlacement,
    gpu_compatible: bool,
    vram_left: u64,
    ram_left: u64,
) -> Vec<String> {
    let name = &request.name;
    let live = request.role.phase() == Phase::Live;
    let total = request.estimate.total_mb();
    let mut out = Vec::new();
    match placement {
        PlannedPlacement::Gpu => {}
        PlannedPlacement::Hybrid {
            gpu_layers,
            cpu_moe_layers: 0,
        } => {
            let n = request.estimate.n_layers.unwrap_or(gpu_layers);
            out.push(format!(
                "{name} : {gpu_layers}/{n} couches sur le GPU, le reste en RAM — plus lent."
            ));
        }
        PlannedPlacement::Hybrid {
            gpu_layers,
            cpu_moe_layers,
        } => {
            out.push(format!(
                "{name} : couches communes sur le GPU, experts de {cpu_moe_layers}/{gpu_layers} \
                 couches en RAM — plus lent qu'entièrement en VRAM."
            ));
        }
        PlannedPlacement::Cpu => {
            // A model whose runtime has no GPU build (empty `gpu_backends`,
            // e.g. sherpa-onnx today) runs on the CPU by design: no warning.
            if budget.has_gpu() && !request.gpu_backends.is_empty() {
                if gpu_compatible {
                    out.push(format!(
                        "{name} ne tient pas dans la VRAM restante ({}) : utilisera la RAM, plus lent.",
                        format_gb(vram_left)
                    ));
                } else {
                    out.push(format!(
                        "{name} ne peut pas utiliser ce GPU : utilisera la RAM, plus lent."
                    ));
                }
            }
            if live && !request.cpu_friendly {
                out.push(format!(
                    "{name} est trop lent sur processeur pour le direct : le texte risque de prendre du retard."
                ));
            }
        }
        PlannedPlacement::CpuMmap => out.push(format!(
            "{name} ne tient pas en RAM (≈ {} nécessaires, {} disponibles) : lecture depuis le \
             disque (SSD), très lent. Réservé au traitement après la réunion.",
            format_gb(total),
            format_gb(ram_left)
        )),
        PlannedPlacement::DoesNotFit => out.push(format!(
            "{name} ne tient pas en mémoire (≈ {} nécessaires ; VRAM libre {}, RAM libre {}).",
            format_gb(total),
            format_gb(vram_left),
            format_gb(ram_left)
        )),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stt(id: &str, role: PlanRole, mb: u64, cpu_friendly: bool) -> ModelRequest {
        ModelRequest {
            id: id.into(),
            name: id.into(),
            role,
            estimate: MemoryEstimate::stt(mb),
            gpu_backends: vec![Backend::Cuda, Backend::Vulkan],
            cpu_friendly,
            mmap: false,
        }
    }

    fn llm(id: &str, role: PlanRole, mb: u64, layers: u32, moe: bool) -> ModelRequest {
        ModelRequest {
            id: id.into(),
            name: id.into(),
            role,
            estimate: MemoryEstimate::llm(mb, Some(layers), moe),
            gpu_backends: vec![Backend::Cuda, Backend::Vulkan],
            cpu_friendly: true,
            mmap: true,
        }
    }

    fn cuda(vram: u64, ram: u64) -> MemoryBudget {
        MemoryBudget::with_gpu(vram, ram, vec![Backend::Cuda, Backend::Vulkan])
    }

    #[test]
    fn margins() {
        assert_eq!(vram_margin_mb(8192), 819);
        assert_eq!(vram_margin_mb(6144), 614);
        assert_eq!(vram_margin_mb(4096), 500);
        assert_eq!(vram_margin_mb(0), 500);
        // max(3 GB, 25 %): the floor rules up to 12 GB.
        assert_eq!(ram_reserve_mb(8192), 3072);
        assert_eq!(ram_reserve_mb(12288), 3072);
        assert_eq!(ram_reserve_mb(16384), 4096);
        assert_eq!(ram_reserve_mb(32768), 8192);
        assert_eq!(ram_reserve_mb(2048), 3072);
    }

    #[test]
    fn budget_from_hardware() {
        // RAM budget = total minus reserve, whatever is free right now.
        let b = MemoryBudget::from_hardware(&HardwareInfo::synthetic(Some(8192), 16384));
        assert_eq!(b.vram_mb, 7792 - 819);
        assert_eq!(b.ram_mb, 16384 - 4096);
        assert_eq!(b.ram_available_mb, Some(12288));
        assert!(b.has_gpu());
        assert!(b.gpu_supports_bf16());

        let b = MemoryBudget::from_hardware(&HardwareInfo::synthetic(None, 8192));
        assert_eq!(b.vram_mb, 0);
        assert_eq!(b.ram_mb, 8192 - 3072);
        assert_eq!(b.ram_available_mb, Some(6144));
        assert!(!b.has_gpu());

        // Tiny machine: the reserve eats everything, never underflows.
        let b = MemoryBudget::from_hardware(&HardwareInfo::synthetic(None, 2048));
        assert_eq!(b.ram_mb, 0);

        // RAM detection failure: no free RAM to compare against.
        let b = MemoryBudget::from_hardware(&HardwareInfo::synthetic(None, 0));
        assert_eq!(b.ram_available_mb, None);

        // Unknown free VRAM: total minus margin.
        let mut hw = HardwareInfo::synthetic(Some(6144), 16384);
        hw.gpus[0].vram_free_mb = None;
        assert_eq!(MemoryBudget::from_hardware(&hw).vram_mb, 6144 - 614);

        // Tiny GPU: margin eats everything, never underflows.
        let mut hw = HardwareInfo::synthetic(Some(2048), 4096);
        hw.gpus[0].vram_free_mb = Some(300);
        assert_eq!(MemoryBudget::from_hardware(&hw).vram_mb, 0);
    }

    #[test]
    fn budget_does_not_follow_the_free_ram() {
        // Old PC of the first field test: 8 GB, only 1.3 GB free.
        let mut hw = HardwareInfo::synthetic(Some(8192), 8192);
        hw.ram_available_mb = 1331;
        hw.gpus[0].compute_capability = Some(ComputeCapability::new(6, 1));
        let b = MemoryBudget::from_hardware(&hw);
        assert_eq!(b.ram_mb, 5120, "not a degenerate 0.3 GB budget");
        assert!(!b.gpu_supports_bf16());
        assert_eq!(b.ram_shortfall_mb(0), None);
        assert_eq!(b.ram_shortfall_mb(800), None);
        assert_eq!(b.ram_shortfall_mb(2000), Some(2000 + 512 - 1331));
        // Explicit budgets know nothing about the free RAM.
        assert_eq!(MemoryBudget::cpu_only(4000).ram_shortfall_mb(4000), None);
    }

    #[test]
    fn cpu_only_runtime_on_a_gpu_machine_is_not_a_warning() {
        // sherpa-onnx model (no GPU build): CPU by design, quietly.
        let mut req = stt("nemotron", PlanRole::LiveStt, 700, true);
        req.gpu_backends.clear();
        let m = &plan_phase(&cuda(7000, 10000), &[req], Phase::Live).models[0];
        assert_eq!(m.placement, PlannedPlacement::Cpu);
        assert_eq!(m.vram_mb, 0);
        assert!(!m.gpu_compatible);
        assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    }

    #[test]
    fn estimates() {
        assert_eq!(MemoryEstimate::stt(1000).total_mb(), 1000 + 250 + 200);
        let e = MemoryEstimate::llm(5600, Some(32), false);
        assert_eq!(e.total_mb(), 5600 + 560 + 400);
        assert_eq!(MemoryEstimate::llm(100, Some(0), false).n_layers, None);
    }

    #[test]
    fn small_model_goes_to_gpu() {
        let plan = plan_phase(
            &cuda(6000, 10000),
            &[stt("a", PlanRole::LiveStt, 1500, false)],
            Phase::Live,
        );
        let m = &plan.models[0];
        assert_eq!(m.placement, PlannedPlacement::Gpu);
        assert_eq!(m.vram_mb, 1500 + 375 + 200);
        assert_eq!(m.ram_mb, 0);
        assert!(m.warnings.is_empty());
    }

    #[test]
    fn priorities_decide_who_gets_the_vram() {
        // Listed in reverse priority order on purpose.
        let requests = [
            stt("final", PlanRole::FinalStt, 2100, false),
            llm("clean", PlanRole::Cleaning, 2700, 32, false),
            stt("live", PlanRole::LiveStt, 1500, false),
        ];
        let plan = plan_phase(&cuda(5600, 10000), &requests, Phase::Live);
        let roles: Vec<_> = plan.models.iter().map(|m| m.role).collect();
        assert_eq!(
            roles,
            [PlanRole::LiveStt, PlanRole::Cleaning, PlanRole::FinalStt]
        );
        assert_eq!(
            plan.get(PlanRole::LiveStt).unwrap().placement,
            PlannedPlacement::Gpu
        );
        assert_eq!(
            plan.get(PlanRole::Cleaning).unwrap().placement,
            PlannedPlacement::Gpu
        );
        let final_pass = plan.get(PlanRole::FinalStt).unwrap();
        assert_eq!(final_pass.placement, PlannedPlacement::Cpu);
        assert!(final_pass.warnings[0].contains("utilisera la RAM, plus lent"));
        assert!(final_pass.warnings[1].contains("trop lent sur processeur"));
        assert!(plan.vram_used_mb() <= 5600);
    }

    #[test]
    fn dense_llm_is_split_by_layers() {
        // 9B: 5600 MB weights, 32 layers (175 MB/layer), overhead 960 MB.
        let req = llm("9b", PlanRole::Summary, 5600, 32, false);
        let plan = plan_phase(&cuda(5130, 10650), &[req], Phase::PostMeeting);
        let m = &plan.models[0];
        let PlannedPlacement::Hybrid {
            gpu_layers,
            cpu_moe_layers,
        } = m.placement
        else {
            panic!("expected hybrid, got {:?}", m.placement);
        };
        assert_eq!(cpu_moe_layers, 0);
        assert_eq!(gpu_layers, (5130 - 960) / 175);
        assert_eq!(m.vram_mb, 960 + u64::from(gpu_layers) * 175);
        assert_eq!(m.ram_mb, 5600 - u64::from(gpu_layers) * 175);
        assert!(m.vram_mb <= 5130);
        assert!(m.warnings[0].contains("couches sur le GPU"));
    }

    #[test]
    fn moe_keeps_experts_in_ram() {
        // 35B-A3B: 21000 MB, 40 layers; experts = 18900 MB (472.5 MB/layer).
        let req = llm("moe", PlanRole::Summary, 21000, 40, true);
        let plan = plan_phase(&cuda(6973, 20889), &[req], Phase::PostMeeting);
        let m = &plan.models[0];
        let PlannedPlacement::Hybrid {
            gpu_layers,
            cpu_moe_layers,
        } = m.placement
        else {
            panic!("expected hybrid, got {:?}", m.placement);
        };
        assert_eq!(gpu_layers, 40, "every layer is offloaded, experts excepted");
        assert!(cpu_moe_layers > 0 && cpu_moe_layers < 40);
        assert!(m.vram_mb <= 6973);
        assert!(m.ram_mb <= 18900);
        assert_eq!(m.vram_mb + m.ram_mb, 21000 + 2100 + 400);
        assert!(m.warnings[0].contains("experts"));
    }

    #[test]
    fn moe_without_enough_ram_is_mmapped_after_the_meeting() {
        let req = llm("moe", PlanRole::Summary, 21000, 40, true);
        let plan = plan_phase(&cuda(6973, 10650), &[req], Phase::PostMeeting);
        let m = &plan.models[0];
        assert_eq!(m.placement, PlannedPlacement::CpuMmap);
        assert_eq!(m.vram_mb, 0);
        assert!(m.warnings[0].contains("SSD"));
    }

    #[test]
    fn live_models_are_never_mmapped() {
        let mut req = llm("big", PlanRole::Cleaning, 21000, 40, false);
        req.mmap = true;
        let plan = plan_phase(&MemoryBudget::cpu_only(8000), &[req], Phase::Live);
        assert_eq!(plan.models[0].placement, PlannedPlacement::DoesNotFit);
        assert!(!plan.all_fit());
        assert!(plan.models[0].warnings[0].contains("ne tient pas en mémoire"));
    }

    #[test]
    fn phases_share_the_gpu_over_time() {
        let requests = [
            stt("live", PlanRole::LiveStt, 1500, false),
            llm("clean", PlanRole::Cleaning, 2700, 32, false),
            stt("final", PlanRole::FinalStt, 950, true),
            llm("sum", PlanRole::Summary, 5600, 32, false),
        ];
        let phased = plan(&cuda(6973, 10650), &requests);
        assert_eq!(phased.live.models.len(), 3);
        assert!(phased.live.get(PlanRole::Summary).is_none());
        assert_eq!(phased.post_meeting.models.len(), 1);
        // After the meeting, the summary gets the whole VRAM back.
        assert_eq!(
            phased.get(PlanRole::Summary).unwrap().placement,
            PlannedPlacement::Gpu
        );
        assert!(phased.all_fit());
        assert_eq!(
            phased.peak_vram_mb(),
            phased
                .live
                .vram_used_mb()
                .max(phased.post_meeting.vram_used_mb())
        );
    }

    #[test]
    fn cpu_only_machine() {
        let requests = [
            stt("live", PlanRole::LiveStt, 700, true),
            llm("clean", PlanRole::Cleaning, 1300, 24, false),
        ];
        let plan = plan_phase(&MemoryBudget::cpu_only(5120), &requests, Phase::Live);
        for m in &plan.models {
            assert_eq!(m.placement, PlannedPlacement::Cpu);
            assert!(!m.gpu_compatible);
            // No GPU at all: running on the CPU is the normal case, no warning.
            assert!(m.warnings.is_empty());
        }
    }

    #[test]
    fn incompatible_backend_falls_back_to_cpu() {
        // CUDA-only model on a Vulkan-only (AMD) GPU.
        let mut req = stt("kyutai", PlanRole::LiveStt, 1500, false);
        req.gpu_backends = vec![Backend::Cuda, Backend::Metal];
        let budget = MemoryBudget::with_gpu(7000, 10000, vec![Backend::Vulkan]);
        let m = &plan_phase(&budget, &[req], Phase::Live).models[0];
        assert_eq!(m.placement, PlannedPlacement::Cpu);
        assert!(!m.gpu_compatible);
        assert!(m.warnings[0].contains("ne peut pas utiliser ce GPU"));
    }

    #[test]
    fn unified_memory_counts_gpu_allocations_in_ram() {
        let budget = MemoryBudget {
            unified_memory: true,
            ..MemoryBudget::with_gpu(10000, 12000, vec![Backend::Metal])
        };
        let mut a = llm("a", PlanRole::Cleaning, 2700, 32, false);
        a.gpu_backends = vec![Backend::Metal];
        let m = &plan_phase(&budget, &[a], Phase::Live).models[0];
        assert_eq!(m.placement, PlannedPlacement::Gpu);
        assert_eq!(m.vram_mb, m.ram_mb);
    }

    #[test]
    fn zero_budget_never_panics() {
        let requests = [
            stt("live", PlanRole::LiveStt, 1500, false),
            llm("sum", PlanRole::Summary, 5600, 32, false),
            llm("moe", PlanRole::Summary, 21000, 40, true),
        ];
        let phased = plan(&MemoryBudget::cpu_only(0), &requests);
        assert_eq!(
            phased.live.models[0].placement,
            PlannedPlacement::DoesNotFit
        );
        assert!(
            phased
                .post_meeting
                .models
                .iter()
                .all(|m| m.placement == PlannedPlacement::DoesNotFit)
        );
        assert!(!phased.all_fit());
    }

    #[test]
    fn format_gb_is_french() {
        assert_eq!(format_gb(1536), "1,5 Go");
        assert_eq!(format_gb(0), "0,0 Go");
    }
}

#[cfg(test)]
mod launch_tests {
    use super::PlannedPlacement;
    use ta_core::placement::{MoeOffload, Placement};

    #[test]
    fn planned_placement_converts_to_launch_contract() {
        let moe = PlannedPlacement::Hybrid {
            gpu_layers: 40,
            cpu_moe_layers: 35,
        }
        .to_launch()
        .unwrap();
        assert_eq!(moe.placement, Placement::Hybrid { gpu_layers: 40 });
        assert_eq!(moe.moe, MoeOffload::FirstLayers(35));
        let dense = PlannedPlacement::Hybrid {
            gpu_layers: 23,
            cpu_moe_layers: 0,
        }
        .to_launch()
        .unwrap();
        assert_eq!(dense.moe, MoeOffload::None);
        assert_eq!(
            PlannedPlacement::Gpu.to_launch().unwrap().placement,
            Placement::Gpu
        );
        assert!(PlannedPlacement::DoesNotFit.to_launch().is_none());
    }
}
