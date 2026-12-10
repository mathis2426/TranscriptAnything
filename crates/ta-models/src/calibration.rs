//! Calibration: proposes the **Léger / Équilibré / Qualité** configurations
//! (doc 07 §2.3, ADR-017). The user picks one, or each model by hand.
//!
//! For each tier and each [`PlanRole`], a *ladder* of catalog models (best
//! first) is filtered by language profile. The tier picks a starting rung;
//! the [memory planner](crate::memory) places the models; while a model is
//! badly placed (live model off the GPU and too slow on CPU, model that does
//! not fit…), a model is moved one rung down and the plan recomputed. Every
//! step down is reported in French ([`Configuration::downgrades`]) so that
//! nothing is silently hidden. The mini-benchmark (tokens/s, real-time
//! factor) will refine these estimates later.
//!
//! Runtimes without a GPU build (sherpa-onnx today, see
//! [`RUNTIME_GPU_BACKENDS`](crate::catalog::RUNTIME_GPU_BACKENDS)) are always
//! planned on the CPU. Tiers that end up with the same models as a better
//! ranked tier are kept in the list but marked unavailable
//! ([`Configuration::available`], [`Configuration::same_as`],
//! [`Configuration::unavailable_reason`]): the UI shows 1 to 3 distinct
//! choices, `Équilibré` always among them. Machine-level warnings (free RAM
//! short right now, old GPU without bf16) go to [`Configuration::warnings`].

use serde::{Deserialize, Serialize};
use ta_core::lang::LanguageProfile;

use crate::catalog::{Accel, Catalog, ModelEntry, ModelKind, ModelStatus, Runtime};
use crate::hardware::HardwareInfo;
use crate::memory::{
    self, MemoryBudget, MemoryEstimate, ModelRequest, Phase, PhasedPlan, PlanRole,
    PlannedPlacement, format_gb,
};

/// Model ladders, best first (doc 07 §3). Entries absent from the catalog or
/// not serving the profile are skipped.
const LADDERS: [(PlanRole, &[&str]); 4] = [
    (
        PlanRole::LiveStt,
        &["kyutai-stt-1b-en_fr", "nemotron-3.5-asr-streaming-0.6b"],
    ),
    (
        PlanRole::Cleaning,
        &["qwen3.5-4b-q4_k_m", "qwen3.5-2b-q4_k_m"],
    ),
    (
        PlanRole::FinalStt,
        &[
            "qwen3-asr-1.7b",
            "canary-1b-v2",
            // CUDA only (GPU installer); measured better than Qwen3-ASR 0.6B
            // on narrow-band noisy French (doc 06 §2.7).
            "whisper-large-v3-turbo",
            "qwen3-asr-0.6b",
            "parakeet-tdt-0.6b-v3",
        ],
    ),
    (
        PlanRole::Summary,
        &[
            "qwen3.6-35b-a3b-q4_k_m",
            "qwen3.5-9b-q4_k_m",
            "qwen3.5-4b-q4_k_m",
        ],
    ),
];

/// Safety bound on the downgrade loop (each step moves one rung down, so the
/// loop ends anyway; this guards against future ladder edits).
const MAX_STEPS: usize = 32;

/// Errors of the calibration.
#[derive(Debug, thiserror::Error)]
pub enum CalibrationError {
    #[error("no catalog model can fill any role for this language profile")]
    NoModels,
}

/// The three proposed configurations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Light,
    Balanced,
    Quality,
}

impl Tier {
    pub const ALL: [Tier; 3] = [Tier::Light, Tier::Balanced, Tier::Quality];

    /// French label.
    pub fn label(self) -> &'static str {
        match self {
            Tier::Light => "Léger",
            Tier::Balanced => "Équilibré",
            Tier::Quality => "Qualité",
        }
    }

    /// Which role gives way first when memory is short. `Quality` protects
    /// the final transcription and shrinks the cleaning LLM first.
    fn downgrade_order(self) -> [PlanRole; 4] {
        match self {
            Tier::Light | Tier::Balanced => [
                PlanRole::Summary,
                PlanRole::FinalStt,
                PlanRole::Cleaning,
                PlanRole::LiveStt,
            ],
            Tier::Quality => [
                PlanRole::Summary,
                PlanRole::Cleaning,
                PlanRole::FinalStt,
                PlanRole::LiveStt,
            ],
        }
    }

    /// Starting rung in a ladder: lightest for `Light`, best dense model for
    /// `Balanced` (MoE kept for `Quality`), best for `Quality`.
    fn start(self, ladder: &[&ModelEntry]) -> usize {
        match self {
            Tier::Light => ladder.len().saturating_sub(1),
            Tier::Balanced => ladder.iter().position(|m| !m.requirements.moe).unwrap_or(0),
            Tier::Quality => 0,
        }
    }
}

/// Qualitative speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speed {
    Fast,
    Medium,
    Slow,
    VerySlow,
    Unavailable,
}

impl Speed {
    pub fn label(self) -> &'static str {
        match self {
            Speed::Fast => "rapide",
            Speed::Medium => "moyen",
            Speed::Slow => "lent",
            Speed::VerySlow => "très lent",
            Speed::Unavailable => "indisponible",
        }
    }
}

/// Qualitative estimate shown next to a configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Estimate {
    /// 1 (basic) to 5 (best of the catalog), from the rungs chosen.
    pub quality: u8,
    /// Latency of the live text (`None` when the profile has no live).
    pub live: Option<Speed>,
    /// Speed of the post-meeting summary.
    pub summary: Speed,
}

impl Estimate {
    /// French label of the quality score.
    pub fn quality_label(&self) -> &'static str {
        match self.quality {
            0..=1 => "basique",
            2 => "correcte",
            3 => "bonne",
            4 => "très bonne",
            _ => "maximale",
        }
    }
}

/// Why a model was moved one rung down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    /// No GPU backend of the machine can run it, and it is too slow on CPU.
    NoGpuAccel,
    /// It lacked memory.
    Memory,
    /// Shrunk to free memory for a lower-priority model.
    MakeRoom,
}

/// Model chosen for a role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleChoice {
    pub role: PlanRole,
    pub model_id: String,
    pub model_name: String,
}

/// One proposed configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Configuration {
    pub tier: Tier,
    /// The configuration to highlight (`Balanced`).
    pub recommended: bool,
    pub choices: Vec<RoleChoice>,
    pub plan: PhasedPlan,
    pub estimate: Estimate,
    /// Steps down taken to fit the machine, in French.
    pub downgrades: Vec<String>,
    /// Machine-level warnings in French: free RAM short right now
    /// (« Fermez des applications… »), GPU without bf16…
    pub warnings: Vec<String>,
    /// `false` when this tier ended up with the same models as a better
    /// ranked one ([`Configuration::same_as`]): not to be offered as a choice.
    /// `Balanced` is always available.
    pub available: bool,
    /// The tier this one collapsed into, when unavailable.
    pub same_as: Option<Tier>,
    /// Why the tier is unavailable, in French (« Qualité indisponible : … »).
    pub unavailable_reason: Option<String>,
}

impl Configuration {
    pub fn choice(&self, role: PlanRole) -> Option<&RoleChoice> {
        self.choices.iter().find(|c| c.role == role)
    }

    /// Every user-facing message: unavailability, steps down, machine
    /// warnings, then placement warnings.
    pub fn messages(&self) -> Vec<String> {
        self.unavailable_reason
            .iter()
            .chain(&self.downgrades)
            .chain(&self.warnings)
            .cloned()
            .chain(self.plan.warnings().map(str::to_owned))
            .collect()
    }
}

/// Builds the planner request for `entry` in `role`, or `None` when the
/// catalog has no size estimate for it. The GPU backends are those of the
/// shipped runtime build ([`ModelEntry::gpu_backends`]): empty for
/// sherpa-onnx models, which the planner then keeps on the CPU.
pub fn request_for(entry: &ModelEntry, role: PlanRole) -> Option<ModelRequest> {
    request_sized(entry, role, entry.size_mb()?)
}

/// Request for `entry` on the machine of `budget`: bf16 weights count twice
/// on a GPU without bf16 support (upcast to f32).
fn request_on(entry: &ModelEntry, role: PlanRole, budget: &MemoryBudget) -> Option<ModelRequest> {
    let size = entry.size_mb()?;
    let factor = if upcast_to_f32(entry, budget) { 2 } else { 1 };
    request_sized(entry, role, size * factor)
}

/// Whether `entry` would run on this GPU with its bf16 weights upcast to f32.
fn upcast_to_f32(entry: &ModelEntry, budget: &MemoryBudget) -> bool {
    entry.requirements.bf16
        && budget.has_gpu()
        && !budget.gpu_supports_bf16()
        && entry
            .gpu_backends()
            .iter()
            .any(|b| budget.gpu_backends.contains(b))
}

fn request_sized(entry: &ModelEntry, role: PlanRole, size: u64) -> Option<ModelRequest> {
    let estimate = match entry.kind {
        ModelKind::Llm => {
            MemoryEstimate::llm(size, entry.requirements.n_layers, entry.requirements.moe)
        }
        _ => MemoryEstimate::stt(size),
    };
    let accel = &entry.requirements.recommended_accel;
    Some(ModelRequest {
        id: entry.id.clone(),
        name: entry.name.clone(),
        role,
        estimate,
        gpu_backends: entry.gpu_backends(),
        cpu_friendly: accel.contains(&Accel::Cpu),
        mmap: entry.runtime == Some(Runtime::LlamaCpp),
    })
}

/// Proposes the three configurations for the detected machine.
pub fn propose(
    hw: &HardwareInfo,
    catalog: &Catalog,
    profile: &LanguageProfile,
) -> Result<Vec<Configuration>, CalibrationError> {
    propose_with_budget(&MemoryBudget::from_hardware(hw), catalog, profile)
}

/// Same as [`propose`] with an explicit budget (advanced mode, tests).
pub fn propose_with_budget(
    budget: &MemoryBudget,
    catalog: &Catalog,
    profile: &LanguageProfile,
) -> Result<Vec<Configuration>, CalibrationError> {
    let ladders = ladders(catalog, profile);
    if ladders.is_empty() {
        return Err(CalibrationError::NoModels);
    }
    let mut built: Vec<(Configuration, Vec<Cause>)> = Tier::ALL
        .iter()
        .map(|&tier| configure(tier, budget, &ladders))
        .collect();
    mark_duplicates(&mut built, budget);
    Ok(built.into_iter().map(|(c, _)| c).collect())
}

/// Marks the tiers whose models equal those of a better ranked tier as
/// unavailable. `Balanced` (recommended) is kept first, then `Quality`, then
/// `Light`; the list keeps the [`Tier::ALL`] order.
fn mark_duplicates(built: &mut [(Configuration, Vec<Cause>)], budget: &MemoryBudget) {
    let mut kept: Vec<usize> = Vec::new();
    for tier in [Tier::Balanced, Tier::Quality, Tier::Light] {
        let Some(i) = built.iter().position(|(c, _)| c.tier == tier) else {
            continue;
        };
        let twin = kept
            .iter()
            .copied()
            .find(|&k| built[k].0.choices == built[i].0.choices);
        let Some(k) = twin else {
            kept.push(i);
            continue;
        };
        let same_as = built[k].0.tier;
        let reason = unavailable_reason(tier, &built[i].1, &built[k].0, budget);
        let config = &mut built[i].0;
        config.available = false;
        config.recommended = false;
        config.same_as = Some(same_as);
        config.unavailable_reason = Some(reason);
    }
}

/// Short French reason why `tier` collapsed into `twin`, a better ranked
/// tier; `causes` are the steps down `tier` itself took.
fn unavailable_reason(
    tier: Tier,
    causes: &[Cause],
    twin: &Configuration,
    budget: &MemoryBudget,
) -> String {
    let label = tier.label();
    if tier == Tier::Light {
        // The better tier stepped down to the lightest models (machine), or
        // the ladders have a single rung (language profile).
        return if twin.downgrades.is_empty() {
            format!("{label} indisponible : aucun modèle plus léger pour ce profil de langue.")
        } else {
            format!(
                "{label} indisponible : {} utilise déjà les modèles les plus légers adaptés à \
                 cette machine.",
                twin.tier.label()
            )
        };
    }
    if causes
        .iter()
        .any(|c| matches!(c, Cause::Memory | Cause::MakeRoom))
    {
        let room = if budget.has_gpu() {
            format!(
                "{} de mémoire graphique et {} de mémoire vive utilisables",
                format_gb(budget.vram_mb),
                format_gb(budget.ram_mb)
            )
        } else {
            format!("{} de mémoire vive utilisables", format_gb(budget.ram_mb))
        };
        format!(
            "{label} indisponible : pas assez de mémoire pour les modèles plus grands ({room})."
        )
    } else if causes.contains(&Cause::NoGpuAccel) {
        format!(
            "{label} indisponible : les modèles plus grands demandent une carte graphique compatible."
        )
    } else {
        format!("{label} indisponible : aucun modèle plus grand pour ce profil de langue.")
    }
}

type Ladder<'a> = (PlanRole, Vec<&'a ModelEntry>);

fn ladders<'a>(catalog: &'a Catalog, profile: &LanguageProfile) -> Vec<Ladder<'a>> {
    // Live roles only exist for profiles that support live transcription.
    let live = profile.supports_live();
    LADDERS
        .iter()
        .filter(|(role, _)| live || role.phase() == Phase::PostMeeting)
        .filter_map(|(role, ids)| {
            let rungs: Vec<&ModelEntry> = ids
                .iter()
                .filter_map(|id| catalog.get(id))
                .filter(|m| m.status != ModelStatus::Rejected)
                .filter(|m| m.roles.contains(&role.catalog_role()) && m.serves_profile(profile))
                .filter(|m| m.size_mb().is_some())
                .collect();
            (!rungs.is_empty()).then_some((*role, rungs))
        })
        .collect()
}

/// Whether the configuration can keep this placement as is.
fn acceptable(role: PlanRole, placement: PlannedPlacement, cpu_friendly: bool) -> bool {
    match placement {
        PlannedPlacement::Gpu => true,
        // Partial offload is fine after the meeting, too slow for the live.
        PlannedPlacement::Hybrid { .. } => role.phase() == Phase::PostMeeting,
        PlannedPlacement::Cpu => cpu_friendly,
        // Reading weights from the SSD is a last resort, never proposed first.
        PlannedPlacement::CpuMmap | PlannedPlacement::DoesNotFit => false,
    }
}

fn configure(
    tier: Tier,
    budget: &MemoryBudget,
    ladders: &[Ladder<'_>],
) -> (Configuration, Vec<Cause>) {
    let mut rung: Vec<usize> = ladders.iter().map(|(_, l)| tier.start(l)).collect();
    let mut downgrades = Vec::new();
    // Role of each entry of `downgrades` / `causes`.
    let mut downgraded: Vec<PlanRole> = Vec::new();
    let mut causes = Vec::new();

    let build = |rung: &[usize]| -> PhasedPlan {
        let requests: Vec<ModelRequest> = ladders
            .iter()
            .zip(rung)
            .filter_map(|((role, ladder), &i)| request_on(ladder[i], *role, budget))
            .collect();
        memory::plan(budget, &requests)
    };

    let mut plan = build(&rung);
    for _ in 0..MAX_STEPS {
        // Badly placed models, with whether the cause is memory (another
        // model could make room) or intrinsic (no compatible GPU backend).
        let bad: Vec<(PlanRole, bool)> = PlanRole::ALL
            .iter()
            .filter_map(|&role| plan.get(role).map(|m| (role, m)))
            .filter(|(role, m)| !acceptable(*role, m.placement, m.cpu_friendly))
            .map(|(role, m)| {
                // On the CPU while a GPU could run it: VRAM was short.
                let memory_issue = m.placement != PlannedPlacement::Cpu || m.gpu_compatible;
                (role, memory_issue)
            })
            .collect();
        if bad.is_empty() {
            break;
        }
        let can_downgrade = |role: PlanRole| {
            ladders
                .iter()
                .position(|(r, _)| *r == role)
                .is_some_and(|idx| rung[idx] + 1 < ladders[idx].1.len())
        };
        // Models that cannot run well on this machine whatever the memory
        // are replaced first; then the tier's order applies.
        let intrinsic = bad
            .iter()
            .find(|(r, memory_issue)| !memory_issue && can_downgrade(*r))
            .map(|(r, _)| *r);
        let candidate = intrinsic.or_else(|| {
            tier.downgrade_order().into_iter().find(|&role| {
                if !can_downgrade(role) {
                    return false;
                }
                let itself_bad = bad.iter().any(|(r, _)| *r == role);
                // Shrinking a higher-priority model of the same phase frees
                // memory for a model that lacks memory.
                let makes_room = bad.iter().any(|(r, memory_issue)| {
                    *memory_issue && r.phase() == role.phase() && role < *r
                });
                itself_bad || makes_room
            })
        });
        let Some(role) = candidate else {
            break;
        };
        let idx = ladders
            .iter()
            .position(|(r, _)| *r == role)
            .expect("candidate comes from the ladders");
        let ladder = &ladders[idx].1;
        let from = ladder[rung[idx]];
        let to = ladder[rung[idx] + 1];
        let cause = match bad.iter().find(|(r, _)| *r == role) {
            Some((_, false)) => Cause::NoGpuAccel,
            Some((_, true)) => Cause::Memory,
            None => Cause::MakeRoom,
        };
        causes.push(cause);
        downgraded.push(role);
        let reason = match cause {
            Cause::NoGpuAccel => "pas d'accélération GPU compatible",
            Cause::Memory => "mémoire insuffisante",
            Cause::MakeRoom => "pour faire de la place aux autres modèles",
        };
        downgrades.push(format!(
            "{} : {} → {} ({reason}).",
            role.label(),
            from.name,
            to.name
        ));
        rung[idx] += 1;
        plan = build(&rung);
    }

    // The greedy steps above may shrink a role for room that a later step
    // frees anyway (Balanced: the final pass drops to the CPU for the 4B
    // cleaning model, which then shrinks to the 2B). Climb back, one rung
    // at a time, wherever the whole plan stays acceptable.
    let all_acceptable = |plan: &PhasedPlan| {
        PlanRole::ALL
            .iter()
            .filter_map(|&role| plan.get(role).map(|m| (role, m)))
            .all(|(role, m)| acceptable(role, m.placement, m.cpu_friendly))
    };
    if all_acceptable(&plan) {
        for role in tier.downgrade_order().into_iter().rev() {
            let Some(idx) = ladders.iter().position(|(r, _)| *r == role) else {
                continue;
            };
            while rung[idx] > tier.start(&ladders[idx].1) {
                let mut up = rung.clone();
                up[idx] -= 1;
                let candidate = build(&up);
                if !all_acceptable(&candidate) {
                    break;
                }
                rung = up;
                plan = candidate;
                if let Some(last) = downgraded.iter().rposition(|r| *r == role) {
                    downgraded.remove(last);
                    downgrades.remove(last);
                    causes.remove(last);
                }
            }
        }
    }

    let choices = ladders
        .iter()
        .zip(&rung)
        .map(|((role, ladder), &i)| RoleChoice {
            role: *role,
            model_id: ladder[i].id.clone(),
            model_name: ladder[i].name.clone(),
        })
        .collect();
    let estimate = estimate(&plan, ladders, &rung);
    let warnings = machine_warnings(budget, ladders, &rung, &plan);
    let config = Configuration {
        tier,
        recommended: tier == Tier::Balanced,
        choices,
        plan,
        estimate,
        downgrades,
        warnings,
        available: true,
        same_as: None,
        unavailable_reason: None,
    };
    (config, causes)
}

/// Warnings about the machine's current state for the chosen models.
fn machine_warnings(
    budget: &MemoryBudget,
    ladders: &[Ladder<'_>],
    rung: &[usize],
    plan: &PhasedPlan,
) -> Vec<String> {
    let mut out = Vec::new();
    for ((_, ladder), &i) in ladders.iter().zip(rung) {
        let entry = ladder[i];
        if upcast_to_f32(entry, budget) {
            let cc = budget
                .gpu_compute_capability
                .map(|cc| format!(" (compute capability {})", cc.label()))
                .unwrap_or_default();
            out.push(format!(
                "{} : ce GPU{cc} ne gère pas le bf16, le modèle tournera en f32 — environ deux \
                 fois plus de mémoire graphique.",
                entry.name
            ));
        }
    }
    let needed = plan.peak_ram_mb();
    if let (Some(missing), Some(free)) = (budget.ram_shortfall_mb(needed), budget.ram_available_mb)
    {
        // At least « 0,1 Go »: never tell the user that 0,0 Go is missing.
        out.push(format!(
            "Fermez des applications : il manque {} de mémoire libre pour cette configuration \
             ({} nécessaires, {} libres actuellement).",
            format_gb(missing.max(103)),
            format_gb(needed),
            format_gb(free)
        ));
    }
    out
}

fn speed_of(placement: PlannedPlacement, cpu_friendly: bool, live: bool) -> Speed {
    match placement {
        PlannedPlacement::Gpu => Speed::Fast,
        PlannedPlacement::Hybrid { .. } => Speed::Medium,
        PlannedPlacement::Cpu if live && !cpu_friendly => Speed::VerySlow,
        PlannedPlacement::Cpu if live => Speed::Medium,
        PlannedPlacement::Cpu => Speed::Slow,
        PlannedPlacement::CpuMmap => Speed::VerySlow,
        PlannedPlacement::DoesNotFit => Speed::Unavailable,
    }
}

fn estimate(plan: &PhasedPlan, ladders: &[Ladder<'_>], rung: &[usize]) -> Estimate {
    // Mean position in the ladders (1.0 = best rung everywhere).
    let positions: Vec<f64> = ladders
        .iter()
        .zip(rung)
        .map(|((_, ladder), &i)| {
            if ladder.len() <= 1 {
                1.0
            } else {
                1.0 - i as f64 / (ladder.len() - 1) as f64
            }
        })
        .collect();
    let mean = positions.iter().sum::<f64>() / positions.len().max(1) as f64;
    let quality = (1.0 + 4.0 * mean).round().clamp(1.0, 5.0) as u8;
    let live = plan
        .live
        .models
        .iter()
        .map(|m| speed_of(m.placement, m.cpu_friendly, true))
        .max();
    let summary = plan
        .post_meeting
        .models
        .iter()
        .map(|m| speed_of(m.placement, m.cpu_friendly, false))
        .max()
        .unwrap_or(Speed::Unavailable);
    Estimate {
        quality,
        live,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::ComputeCapability;
    use std::path::Path;

    fn catalog() -> Catalog {
        Catalog::load(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models/catalog.json"))
            .expect("catalog loads")
    }

    fn configs(vram: Option<u64>, ram: u64) -> Vec<Configuration> {
        let hw = HardwareInfo::synthetic(vram, ram);
        propose(&hw, &catalog(), &LanguageProfile::FrEnMixed).expect("configurations")
    }

    fn pick(configs: &[Configuration], tier: Tier) -> &Configuration {
        configs.iter().find(|c| c.tier == tier).expect("tier")
    }

    fn id(c: &Configuration, role: PlanRole) -> &str {
        &c.choice(role).expect("role").model_id
    }

    fn placement(c: &Configuration, role: PlanRole) -> PlannedPlacement {
        c.plan.get(role).expect("placed").placement
    }

    /// Hardware of the first field test (doc 07 §7.1), an old PC outside
    /// the targets: GTX 1080 (Pascal, CC 6.1) with 6.2 GB of VRAM free,
    /// 8 GB of RAM of which only 1.3 GB free.
    fn old_pc() -> HardwareInfo {
        let mut hw = HardwareInfo::synthetic(Some(8192), 8192);
        hw.gpus[0].vram_free_mb = Some(6348);
        hw.gpus[0].compute_capability = Some(ComputeCapability::new(6, 1));
        hw.ram_available_mb = 1331;
        hw
    }

    fn is_sherpa(cat: &Catalog, id: &str) -> bool {
        cat.get(id).and_then(|m| m.runtime) == Some(Runtime::SherpaOnnx)
    }

    fn available(all: &[Configuration]) -> Vec<Tier> {
        all.iter().filter(|c| c.available).map(|c| c.tier).collect()
    }

    fn has_warning(c: &Configuration, needle: &str) -> bool {
        c.warnings.iter().any(|w| w.contains(needle))
    }

    /// Invariants that hold for every proposed configuration.
    fn check_invariants(all: &[Configuration]) {
        let cat = catalog();
        assert_eq!(all.len(), 3);
        assert_eq!(
            all.iter().map(|c| c.tier).collect::<Vec<_>>(),
            Tier::ALL.to_vec()
        );
        let recommended: Vec<_> = all.iter().filter(|c| c.recommended).collect();
        assert_eq!(recommended.len(), 1);
        assert_eq!(recommended[0].tier, Tier::Balanced);
        assert!(recommended[0].available);
        for c in all {
            for phase in [&c.plan.live, &c.plan.post_meeting] {
                assert!(phase.vram_used_mb() <= phase.vram_budget_mb, "{c:#?}");
                assert!(phase.ram_used_mb() <= phase.ram_budget_mb, "{c:#?}");
            }
            assert!(c.plan.all_fit(), "{:?}: {:#?}", c.tier, c.plan);
            assert!((1..=5).contains(&c.estimate.quality));
            assert_eq!(c.choices.len(), 4);
            // sherpa-onnx has no GPU build yet: never planned on the GPU.
            for m in c.plan.live.models.iter().chain(&c.plan.post_meeting.models) {
                if is_sherpa(&cat, &m.id) {
                    assert_eq!(m.vram_mb, 0, "{} on the GPU", m.id);
                    assert!(
                        matches!(
                            m.placement,
                            PlannedPlacement::Cpu | PlannedPlacement::CpuMmap
                        ),
                        "{}: {:?}",
                        m.id,
                        m.placement
                    );
                }
            }
            if c.available {
                assert_eq!(c.same_as, None);
                assert_eq!(c.unavailable_reason, None);
            } else {
                // Collapsed into an available tier with exactly its models.
                let twin = pick(all, c.same_as.expect("same_as"));
                assert!(twin.available);
                assert_eq!(twin.choices, c.choices);
                assert!(!c.recommended);
                let reason = c.unavailable_reason.as_deref().expect("reason");
                assert!(
                    reason.starts_with(&format!("{} indisponible : ", c.tier.label())),
                    "{reason}"
                );
            }
        }
        // The configurations offered are pairwise distinct.
        let offered: Vec<_> = all.iter().filter(|c| c.available).collect();
        for (i, a) in offered.iter().enumerate() {
            for b in &offered[i + 1..] {
                assert_ne!(a.choices, b.choices, "{:?} == {:?}", a.tier, b.tier);
            }
        }
        // Quality never ranks below Light.
        assert!(
            pick(all, Tier::Quality).estimate.quality >= pick(all, Tier::Light).estimate.quality
        );
    }

    /// Target PC A: RTX-class 8 GB of VRAM, 16 GB of RAM.
    #[test]
    fn gpu_8gb_ram_16gb() {
        let all = configs(Some(8192), 16384);
        check_invariants(&all);
        assert_eq!(available(&all), Tier::ALL.to_vec(), "three distinct tiers");
        for c in &all {
            // 12 GB budget (16 - 4 reserved), 12 GB free: nothing to warn about.
            assert_eq!(c.plan.live.ram_budget_mb, 12288);
            assert!(c.warnings.is_empty(), "{:?}", c.warnings);
        }

        // Light: the sherpa-onnx models run on the CPU, the LLMs on the GPU.
        let light = pick(&all, Tier::Light);
        assert_eq!(
            id(light, PlanRole::LiveStt),
            "nemotron-3.5-asr-streaming-0.6b"
        );
        assert_eq!(id(light, PlanRole::Cleaning), "qwen3.5-2b-q4_k_m");
        assert_eq!(id(light, PlanRole::Summary), "qwen3.5-4b-q4_k_m");
        assert_eq!(placement(light, PlanRole::LiveStt), PlannedPlacement::Cpu);
        assert_eq!(placement(light, PlanRole::Cleaning), PlannedPlacement::Gpu);
        assert_eq!(placement(light, PlanRole::FinalStt), PlannedPlacement::Cpu);
        assert_eq!(placement(light, PlanRole::Summary), PlannedPlacement::Gpu);
        // CPU by design: no "cannot use this GPU" noise.
        assert!(
            light
                .plan
                .get(PlanRole::LiveStt)
                .unwrap()
                .warnings
                .is_empty()
        );

        // Doc 07 §3: Kyutai + Qwen3.5-4B live, the final pass shrinks to
        // fit (Whisper turbo q5_0 on the GPU, doc 06 §2.7), the 9B summary
        // entirely in VRAM after the meeting.
        let balanced = pick(&all, Tier::Balanced);
        assert_eq!(id(balanced, PlanRole::LiveStt), "kyutai-stt-1b-en_fr");
        assert_eq!(id(balanced, PlanRole::Cleaning), "qwen3.5-4b-q4_k_m");
        assert_eq!(id(balanced, PlanRole::FinalStt), "whisper-large-v3-turbo");
        assert_eq!(
            placement(balanced, PlanRole::FinalStt),
            PlannedPlacement::Gpu
        );
        assert_eq!(id(balanced, PlanRole::Summary), "qwen3.5-9b-q4_k_m");
        assert_eq!(
            placement(balanced, PlanRole::Summary),
            PlannedPlacement::Gpu
        );
        assert_eq!(
            placement(balanced, PlanRole::LiveStt),
            PlannedPlacement::Gpu
        );
        assert_eq!(
            placement(balanced, PlanRole::Cleaning),
            PlannedPlacement::Gpu
        );
        assert!(!balanced.downgrades.is_empty());

        // Quality keeps the 1.7B final pass by shrinking the cleaning LLM;
        // the MoE does not fit in 16 GB of RAM: back to the 9B, reported.
        let quality = pick(&all, Tier::Quality);
        assert_eq!(id(quality, PlanRole::FinalStt), "qwen3-asr-1.7b");
        assert_eq!(
            placement(quality, PlanRole::FinalStt),
            PlannedPlacement::Gpu
        );
        assert_eq!(id(quality, PlanRole::Cleaning), "qwen3.5-2b-q4_k_m");
        assert_eq!(id(quality, PlanRole::Summary), "qwen3.5-9b-q4_k_m");
        assert!(quality.downgrades.iter().any(|d| d.contains("Qwen3.6")));
    }

    /// Target PC B with 16 GB of RAM.
    #[test]
    fn gpu_6gb_ram_16gb() {
        let all = configs(Some(6144), 16384);
        check_invariants(&all);

        // Doc 07 §3: Kyutai + Qwen3.5-2B live, 9B summary in hybrid mode.
        // The final pass climbs back to Whisper on the GPU once the cleaning
        // model has shrunk (doc 06 §2.7): Kyutai + Whisper + 2B ≈ 5 GB.
        let balanced = pick(&all, Tier::Balanced);
        assert_eq!(id(balanced, PlanRole::LiveStt), "kyutai-stt-1b-en_fr");
        assert_eq!(id(balanced, PlanRole::Cleaning), "qwen3.5-2b-q4_k_m");
        assert_eq!(id(balanced, PlanRole::FinalStt), "whisper-large-v3-turbo");
        assert_eq!(
            placement(balanced, PlanRole::FinalStt),
            PlannedPlacement::Gpu
        );
        assert!(
            !balanced
                .downgrades
                .iter()
                .any(|d| d.contains("→ Qwen3-ASR 0.6B")),
            "{:?}",
            balanced.downgrades
        );
        assert_eq!(id(balanced, PlanRole::Summary), "qwen3.5-9b-q4_k_m");
        assert!(matches!(
            placement(balanced, PlanRole::Summary),
            PlannedPlacement::Hybrid {
                cpu_moe_layers: 0,
                ..
            }
        ));
        assert_eq!(balanced.estimate.summary, Speed::Medium);
        assert_eq!(
            placement(balanced, PlanRole::LiveStt),
            PlannedPlacement::Gpu
        );
        assert_eq!(
            placement(balanced, PlanRole::Cleaning),
            PlannedPlacement::Gpu
        );

        let light = pick(&all, Tier::Light);
        assert!(light.available);
        assert_eq!(placement(light, PlanRole::LiveStt), PlannedPlacement::Cpu);
        assert_eq!(placement(light, PlanRole::Cleaning), PlannedPlacement::Gpu);
        assert_eq!(placement(light, PlanRole::Summary), PlannedPlacement::Gpu);

        // 5 GB of VRAM cannot hold the 1.7B final pass next to Kyutai, and
        // the MoE needs more RAM: Quality would repeat Balanced.
        let quality = pick(&all, Tier::Quality);
        assert!(!quality.available);
        assert_eq!(quality.same_as, Some(Tier::Balanced));
        let reason = quality.unavailable_reason.as_deref().unwrap();
        assert!(reason.contains("pas assez de mémoire"), "{reason}");
        assert!(reason.contains("mémoire graphique"), "{reason}");
        assert!(quality.messages()[0].starts_with("Qualité indisponible"));
        assert_eq!(available(&all), [Tier::Light, Tier::Balanced]);
    }

    /// Target PC B with 8 GB of RAM: 5 GB budget, never the free RAM.
    #[test]
    fn gpu_6gb_ram_8gb() {
        let all = configs(Some(6144), 8192);
        check_invariants(&all);
        for c in &all {
            assert_eq!(c.plan.live.ram_budget_mb, 5120);
            assert_eq!(c.plan.post_meeting.ram_budget_mb, 5120);
            // 6 GB free covers every configuration.
            assert!(c.warnings.is_empty(), "{:?}", c.warnings);
        }
        let balanced = pick(&all, Tier::Balanced);
        assert_eq!(id(balanced, PlanRole::LiveStt), "kyutai-stt-1b-en_fr");
        assert_eq!(id(balanced, PlanRole::Cleaning), "qwen3.5-2b-q4_k_m");
        // Doc 07 §6: the 9B summary still runs, a few layers in RAM.
        assert_eq!(id(balanced, PlanRole::Summary), "qwen3.5-9b-q4_k_m");
        assert!(matches!(
            placement(balanced, PlanRole::Summary),
            PlannedPlacement::Hybrid { .. }
        ));
        // Doc 07 §6: no Quality MoE with 8 GB of RAM.
        assert_eq!(available(&all), [Tier::Light, Tier::Balanced]);
        assert_eq!(pick(&all, Tier::Quality).same_as, Some(Tier::Balanced));
    }

    /// Target PC B with 32 GB of RAM: the MoE makes Quality distinct.
    #[test]
    fn gpu_6gb_ram_32gb() {
        let all = configs(Some(6144), 32768);
        check_invariants(&all);
        assert_eq!(available(&all), Tier::ALL.to_vec());
        let quality = pick(&all, Tier::Quality);
        assert_eq!(id(quality, PlanRole::Summary), "qwen3.6-35b-a3b-q4_k_m");
        assert!(matches!(
            placement(quality, PlanRole::Summary),
            PlannedPlacement::Hybrid { cpu_moe_layers, .. } if cpu_moe_layers > 0
        ));
        // 32 GB - 8 GB reserved.
        assert_eq!(quality.plan.post_meeting.ram_budget_mb, 24576);
    }

    /// Old PC of the field test: a warning, not a degenerate budget.
    #[test]
    fn old_pc_warns_instead_of_shrinking_the_budget() {
        let all = propose(&old_pc(), &catalog(), &LanguageProfile::FrEnMixed).unwrap();
        check_invariants(&all);
        for c in all.iter().filter(|c| c.available) {
            // 8 GB - 3 GB reserved, not 1.3 GB free minus a margin.
            assert_eq!(c.plan.live.ram_budget_mb, 5120);
            assert!(
                has_warning(c, "Fermez des applications : il manque"),
                "{:?}: {:?}",
                c.tier,
                c.warnings
            );
            assert!(c.messages().iter().any(|m| m.contains("Fermez")));
        }

        // Pascal has no bf16: Kyutai in f32 (≈ 3.9 GB) no longer fits next
        // to the cleaning LLM in 5.4 GB of VRAM: Balanced steps down to
        // Nemotron. The VRAM freed lets the final passes climb back to the
        // GPU: Whisper next to the 4B (Balanced), Qwen3-ASR 1.7B next to the
        // 2B (Quality, which shrinks the cleaning model first).
        let balanced = pick(&all, Tier::Balanced);
        assert_eq!(
            id(balanced, PlanRole::LiveStt),
            "nemotron-3.5-asr-streaming-0.6b"
        );
        assert_eq!(id(balanced, PlanRole::Summary), "qwen3.5-9b-q4_k_m");
        assert_eq!(id(balanced, PlanRole::FinalStt), "whisper-large-v3-turbo");
        assert!(balanced.downgrades.iter().any(|d| d.contains("Kyutai")));
        let quality = pick(&all, Tier::Quality);
        assert_eq!(id(quality, PlanRole::FinalStt), "qwen3-asr-1.7b");
        assert_eq!(
            available(&all),
            [Tier::Light, Tier::Balanced, Tier::Quality]
        );
    }

    /// Pascal GPU (CC 6.1) with its whole VRAM free: Kyutai runs in f32.
    #[test]
    fn gpu_without_bf16_doubles_the_kyutai_estimate() {
        let mut hw = HardwareInfo::synthetic(Some(8192), 16384);
        hw.gpus[0].compute_capability = Some(ComputeCapability::new(6, 1));
        let all = propose(&hw, &catalog(), &LanguageProfile::FrEnMixed).unwrap();
        check_invariants(&all);
        let balanced = pick(&all, Tier::Balanced);
        assert_eq!(id(balanced, PlanRole::LiveStt), "kyutai-stt-1b-en_fr");
        let kyutai = balanced.plan.get(PlanRole::LiveStt).unwrap();
        assert_eq!(kyutai.placement, PlannedPlacement::Gpu);
        assert_eq!(kyutai.vram_mb, MemoryEstimate::stt(2 * 1500).total_mb());
        assert!(has_warning(balanced, "bf16"), "{:?}", balanced.warnings);
        assert!(has_warning(balanced, "6.1"));
        assert!(!has_warning(pick(&all, Tier::Light), "bf16"), "no Kyutai");

        // Same card with bf16 (Ampere): normal estimate, no warning.
        let ampere = configs(Some(8192), 16384);
        let balanced = pick(&ampere, Tier::Balanced);
        let kyutai = balanced.plan.get(PlanRole::LiveStt).unwrap();
        assert_eq!(kyutai.vram_mb, MemoryEstimate::stt(1500).total_mb());
        assert!(!has_warning(balanced, "bf16"));
    }

    #[test]
    fn free_ram_warning_quantifies_the_shortfall() {
        let mut hw = HardwareInfo::synthetic(Some(8192), 16384);
        hw.ram_available_mb = 1024;
        let all = propose(&hw, &catalog(), &LanguageProfile::FrEnMixed).unwrap();
        let light = pick(&all, Tier::Light);
        let needed = light.plan.peak_ram_mb();
        let missing = needed + memory::RAM_FREE_HEADROOM_MB - 1024;
        let expected = format!("il manque {} de mémoire libre", format_gb(missing));
        assert!(has_warning(light, &expected), "{:?}", light.warnings);
        // Same models as with plenty of free RAM: warned, not downgraded.
        let roomy = configs(Some(8192), 16384);
        for tier in Tier::ALL {
            assert_eq!(pick(&all, tier).choices, pick(&roomy, tier).choices);
        }
    }

    #[test]
    fn cpu_only_ram_8gb() {
        let all = configs(None, 8192);
        check_invariants(&all);
        for c in &all {
            // Kyutai is too slow without GPU: always replaced by Nemotron.
            assert_eq!(id(c, PlanRole::LiveStt), "nemotron-3.5-asr-streaming-0.6b");
            assert_eq!(id(c, PlanRole::FinalStt), "qwen3-asr-0.6b");
            assert_eq!(c.plan.peak_vram_mb(), 0);
            for m in c.plan.live.models.iter() {
                assert_eq!(m.placement, PlannedPlacement::Cpu);
                assert!(m.cpu_friendly);
            }
            assert_ne!(c.estimate.live, Some(Speed::VerySlow));
            assert!(c.warnings.is_empty(), "{:?}", c.warnings);
        }
        let balanced = pick(&all, Tier::Balanced);
        assert!(
            balanced
                .downgrades
                .iter()
                .any(|d| d.contains("pas d'accélération GPU compatible"))
        );
        // The 9B summary does not fit in 5 GB of RAM: 4B on CPU.
        assert_eq!(id(balanced, PlanRole::Summary), "qwen3.5-4b-q4_k_m");
        assert_eq!(
            placement(balanced, PlanRole::Summary),
            PlannedPlacement::Cpu
        );
        // Balanced already stepped down to the lightest models: one choice.
        assert_eq!(available(&all), [Tier::Balanced]);
        let light = pick(&all, Tier::Light);
        assert_eq!(light.same_as, Some(Tier::Balanced));
        assert!(
            light
                .unavailable_reason
                .as_deref()
                .unwrap()
                .contains("Équilibré utilise déjà")
        );
        let quality = pick(&all, Tier::Quality);
        let reason = quality.unavailable_reason.as_deref().unwrap();
        assert!(reason.contains("mémoire vive"), "{reason}");
        assert!(!reason.contains("graphique"), "{reason}");
    }

    #[test]
    fn gpu_8gb_ram_32gb_quality_moe() {
        let all = configs(Some(8192), 32768);
        check_invariants(&all);
        let quality = pick(&all, Tier::Quality);
        assert_eq!(id(quality, PlanRole::Summary), "qwen3.6-35b-a3b-q4_k_m");
        let PlannedPlacement::Hybrid {
            gpu_layers,
            cpu_moe_layers,
        } = placement(quality, PlanRole::Summary)
        else {
            panic!("MoE should be hybrid: {:#?}", quality.plan.post_meeting);
        };
        assert_eq!(gpu_layers, 40);
        assert!(cpu_moe_layers > 0);
        assert!(quality.messages().iter().any(|m| m.contains("experts")));
        assert_eq!(quality.estimate.summary, Speed::Medium);
        // Balanced stays on the dense 9B, entirely in VRAM.
        let balanced = pick(&all, Tier::Balanced);
        assert!(quality.estimate.quality >= balanced.estimate.quality);
        assert_eq!(id(balanced, PlanRole::Summary), "qwen3.5-9b-q4_k_m");
        assert_eq!(
            placement(balanced, PlanRole::Summary),
            PlannedPlacement::Gpu
        );
    }

    #[test]
    fn sherpa_models_stay_on_the_cpu_even_with_a_huge_gpu() {
        let cat = catalog();
        let all = configs(Some(24576), 65536);
        check_invariants(&all);
        let sherpa_seen = all
            .iter()
            .flat_map(|c| c.plan.live.models.iter())
            .filter(|m| is_sherpa(&cat, &m.id))
            .inspect(|m| assert_eq!(m.placement, PlannedPlacement::Cpu))
            .count();
        assert!(sherpa_seen > 0, "Light uses Nemotron and Qwen3-ASR 0.6B");
        // The request itself carries no GPU backend.
        let nemotron = cat.get("nemotron-3.5-asr-streaming-0.6b").unwrap();
        let req = request_for(nemotron, PlanRole::LiveStt).unwrap();
        assert!(req.gpu_backends.is_empty());
        assert!(req.cpu_friendly);
    }

    #[test]
    fn amd_gpu_without_cuda_avoids_kyutai() {
        let mut hw = HardwareInfo::synthetic(Some(8192), 16384);
        hw.gpus[0].vendor = crate::hardware::GpuVendor::Amd;
        hw.gpus[0].backends = vec![Accel::Vulkan];
        hw.gpus[0].compute_capability = None;
        let all = propose(&hw, &catalog(), &LanguageProfile::FrEnMixed).unwrap();
        check_invariants(&all);
        let balanced = pick(&all, Tier::Balanced);
        assert_eq!(
            id(balanced, PlanRole::LiveStt),
            "nemotron-3.5-asr-streaming-0.6b"
        );
        // sherpa-onnx is CPU-only today (it used to be planned on Vulkan).
        assert_eq!(
            placement(balanced, PlanRole::LiveStt),
            PlannedPlacement::Cpu
        );
        // The LLMs (llama.cpp) do use Vulkan.
        assert_eq!(
            placement(balanced, PlanRole::Cleaning),
            PlannedPlacement::Gpu
        );
    }

    #[test]
    fn single_rung_ladders_collapse_with_a_profile_reason() {
        // Only the 9B summary is left: every tier is the same.
        let mut cat = catalog();
        cat.models
            .retain(|m| m.kind != ModelKind::Llm || m.id == "qwen3.5-9b-q4_k_m");
        let profile = LanguageProfile::Other {
            lang: Some("de".into()),
        };
        let hw = HardwareInfo::synthetic(Some(8192), 16384);
        let all = propose(&hw, &cat, &profile).unwrap();
        assert_eq!(available(&all), [Tier::Balanced]);
        assert!(
            pick(&all, Tier::Light)
                .unavailable_reason
                .as_deref()
                .unwrap()
                .contains("aucun modèle plus léger")
        );
        assert!(
            pick(&all, Tier::Quality)
                .unavailable_reason
                .as_deref()
                .unwrap()
                .contains("aucun modèle plus grand")
        );
    }

    #[test]
    fn configuration_json_shape() {
        let all = configs(Some(6144), 16384);
        let json = serde_json::to_value(&all).unwrap();
        let quality = &json[2];
        assert_eq!(quality["tier"], "quality");
        assert_eq!(quality["available"], false);
        assert_eq!(quality["same_as"], "balanced");
        assert!(quality["unavailable_reason"].is_string());
        assert!(quality["warnings"].is_array());
        assert_eq!(json[1]["available"], true);
        assert!(json[1]["same_as"].is_null());
        let back: Vec<Configuration> = serde_json::from_value(json).unwrap();
        assert_eq!(back, all);
    }

    #[test]
    fn monolingual_profile_uses_its_own_ladders() {
        let hw = HardwareInfo::synthetic(Some(8192), 16384);
        let all = propose(&hw, &catalog(), &LanguageProfile::French).unwrap();
        let balanced = pick(&all, Tier::Balanced);
        assert_eq!(
            id(balanced, PlanRole::LiveStt),
            "nemotron-3.5-asr-streaming-0.6b"
        );
        assert_eq!(id(balanced, PlanRole::FinalStt), "canary-1b-v2");
    }

    #[test]
    fn profile_without_live_only_plans_the_summary() {
        let hw = HardwareInfo::synthetic(Some(8192), 16384);
        let profile = LanguageProfile::Other {
            lang: Some("de".into()),
        };
        let all = propose(&hw, &catalog(), &profile).unwrap();
        for c in &all {
            assert!(c.plan.live.models.is_empty());
            assert!(c.choice(PlanRole::Summary).is_some());
            assert_eq!(c.choices.len(), 1);
            assert_eq!(c.estimate.live, None);
        }
    }

    #[test]
    fn empty_catalog_is_an_error() {
        let mut cat = catalog();
        cat.models.clear();
        assert!(matches!(
            propose(
                &HardwareInfo::synthetic(None, 8192),
                &cat,
                &LanguageProfile::FrEnMixed
            ),
            Err(CalibrationError::NoModels)
        ));
    }

    #[test]
    fn tiny_machine_reports_instead_of_hiding() {
        // 2 GB of RAM, no GPU: nothing fits, the configurations still exist
        // and say so.
        let all = configs(None, 2048);
        assert_eq!(all.len(), 3);
        let light = pick(&all, Tier::Light);
        assert!(!light.plan.all_fit() || light.plan.peak_ram_mb() <= 1024);
        assert!(!light.messages().is_empty());
    }

    #[test]
    fn every_ladder_model_has_estimates() {
        let cat = catalog();
        for (role, ids) in LADDERS {
            for id in ids {
                let entry = cat
                    .get(id)
                    .unwrap_or_else(|| panic!("{id} missing from catalog"));
                let req = request_for(entry, role).unwrap_or_else(|| panic!("{id}: no size"));
                if entry.kind == ModelKind::Llm {
                    assert!(req.estimate.n_layers.is_some(), "{id}: n_layers");
                    assert!(req.mmap);
                }
            }
        }
    }
}
