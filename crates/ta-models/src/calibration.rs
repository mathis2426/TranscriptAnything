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

use serde::{Deserialize, Serialize};
use ta_core::lang::LanguageProfile;

use crate::catalog::{Accel, Catalog, ModelEntry, ModelKind, ModelStatus, Runtime};
use crate::hardware::HardwareInfo;
use crate::memory::{
    self, MemoryBudget, MemoryEstimate, ModelRequest, Phase, PhasedPlan, PlanRole, PlannedPlacement,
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
}

impl Configuration {
    pub fn choice(&self, role: PlanRole) -> Option<&RoleChoice> {
        self.choices.iter().find(|c| c.role == role)
    }

    /// Every user-facing message: steps down, then placement warnings.
    pub fn messages(&self) -> Vec<String> {
        self.downgrades
            .iter()
            .cloned()
            .chain(self.plan.warnings().map(str::to_owned))
            .collect()
    }
}

/// Builds the planner request for `entry` in `role`, or `None` when the
/// catalog has no size estimate for it.
pub fn request_for(entry: &ModelEntry, role: PlanRole) -> Option<ModelRequest> {
    let size = entry.size_mb()?;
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
        gpu_backends: accel.iter().copied().filter(|a| *a != Accel::Cpu).collect(),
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
    Ok(Tier::ALL
        .iter()
        .map(|&tier| configure(tier, budget, &ladders))
        .collect())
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

fn configure(tier: Tier, budget: &MemoryBudget, ladders: &[Ladder<'_>]) -> Configuration {
    let mut rung: Vec<usize> = ladders.iter().map(|(_, l)| tier.start(l)).collect();
    let mut downgrades = Vec::new();

    let build = |rung: &[usize]| -> PhasedPlan {
        let requests: Vec<ModelRequest> = ladders
            .iter()
            .zip(rung)
            .filter_map(|((role, ladder), &i)| request_for(ladder[i], *role))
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
        let reason = match bad.iter().find(|(r, _)| *r == role) {
            Some((_, false)) => "pas d'accélération GPU compatible",
            Some((_, true)) => "mémoire insuffisante",
            None => "pour faire de la place aux autres modèles",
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
    Configuration {
        tier,
        recommended: tier == Tier::Balanced,
        choices,
        plan,
        estimate,
        downgrades,
    }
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

    /// Invariants that hold for every proposed configuration.
    fn check_invariants(all: &[Configuration]) {
        assert_eq!(all.len(), 3);
        assert_eq!(
            all.iter().map(|c| c.tier).collect::<Vec<_>>(),
            Tier::ALL.to_vec()
        );
        assert_eq!(all.iter().filter(|c| c.recommended).count(), 1);
        for c in all {
            for phase in [&c.plan.live, &c.plan.post_meeting] {
                assert!(phase.vram_used_mb() <= phase.vram_budget_mb, "{c:#?}");
                assert!(phase.ram_used_mb() <= phase.ram_budget_mb, "{c:#?}");
            }
            assert!(c.plan.all_fit(), "{:?}: {:#?}", c.tier, c.plan);
            assert!((1..=5).contains(&c.estimate.quality));
            assert_eq!(c.choices.len(), 4);
        }
        // Quality never ranks below Light.
        assert!(
            pick(all, Tier::Quality).estimate.quality >= pick(all, Tier::Light).estimate.quality
        );
    }

    #[test]
    fn gpu_8gb_ram_16gb() {
        let all = configs(Some(8192), 16384);
        check_invariants(&all);

        let light = pick(&all, Tier::Light);
        assert_eq!(
            id(light, PlanRole::LiveStt),
            "nemotron-3.5-asr-streaming-0.6b"
        );
        assert_eq!(id(light, PlanRole::Cleaning), "qwen3.5-2b-q4_k_m");
        assert_eq!(id(light, PlanRole::Summary), "qwen3.5-4b-q4_k_m");
        assert!(
            light
                .plan
                .live
                .models
                .iter()
                .all(|m| m.placement == PlannedPlacement::Gpu)
        );

        // Doc 07 §3: Kyutai + Qwen3.5-4B live, the final pass shrinks to
        // fit, the 9B summary entirely in VRAM after the meeting.
        let balanced = pick(&all, Tier::Balanced);
        assert_eq!(id(balanced, PlanRole::LiveStt), "kyutai-stt-1b-en_fr");
        assert_eq!(id(balanced, PlanRole::Cleaning), "qwen3.5-4b-q4_k_m");
        assert_eq!(id(balanced, PlanRole::FinalStt), "qwen3-asr-0.6b");
        assert_eq!(id(balanced, PlanRole::Summary), "qwen3.5-9b-q4_k_m");
        assert_eq!(
            placement(balanced, PlanRole::Summary),
            PlannedPlacement::Gpu
        );
        assert!(
            balanced
                .plan
                .live
                .models
                .iter()
                .all(|m| m.placement == PlannedPlacement::Gpu)
        );
        assert_eq!(balanced.estimate.live, Some(Speed::Fast));
        assert!(!balanced.downgrades.is_empty());

        // Quality keeps the 1.7B final pass by shrinking the cleaning LLM;
        // the MoE does not fit in 16 GB of RAM: back to the 9B, reported.
        let quality = pick(&all, Tier::Quality);
        assert_eq!(id(quality, PlanRole::FinalStt), "qwen3-asr-1.7b");
        assert_eq!(id(quality, PlanRole::Cleaning), "qwen3.5-2b-q4_k_m");
        assert_eq!(id(quality, PlanRole::Summary), "qwen3.5-9b-q4_k_m");
        assert!(quality.downgrades.iter().any(|d| d.contains("Qwen3.6")));
    }

    #[test]
    fn gpu_6gb_ram_16gb() {
        let all = configs(Some(6144), 16384);
        check_invariants(&all);

        // Doc 07 §3: Kyutai + Qwen3.5-2B live, 9B summary in hybrid mode.
        let balanced = pick(&all, Tier::Balanced);
        assert_eq!(id(balanced, PlanRole::LiveStt), "kyutai-stt-1b-en_fr");
        assert_eq!(id(balanced, PlanRole::Cleaning), "qwen3.5-2b-q4_k_m");
        assert_eq!(id(balanced, PlanRole::FinalStt), "qwen3-asr-0.6b");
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
        assert!(
            light
                .plan
                .live
                .models
                .iter()
                .all(|m| m.placement == PlannedPlacement::Gpu)
        );
        assert_eq!(placement(light, PlanRole::Summary), PlannedPlacement::Gpu);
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
        }
        let balanced = pick(&all, Tier::Balanced);
        assert!(
            balanced
                .downgrades
                .iter()
                .any(|d| d.contains("pas d'accélération GPU compatible"))
        );
        // The 9B summary does not fit in ≈ 5 GB of RAM: 4B on CPU.
        assert_eq!(id(balanced, PlanRole::Summary), "qwen3.5-4b-q4_k_m");
        assert_eq!(
            placement(balanced, PlanRole::Summary),
            PlannedPlacement::Cpu
        );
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
    fn amd_gpu_without_cuda_avoids_kyutai() {
        let mut hw = HardwareInfo::synthetic(Some(8192), 16384);
        hw.gpus[0].vendor = crate::hardware::GpuVendor::Amd;
        hw.gpus[0].backends = vec![Accel::Vulkan];
        let all = propose(&hw, &catalog(), &LanguageProfile::FrEnMixed).unwrap();
        check_invariants(&all);
        let balanced = pick(&all, Tier::Balanced);
        assert_eq!(
            id(balanced, PlanRole::LiveStt),
            "nemotron-3.5-asr-streaming-0.6b"
        );
        assert_eq!(
            placement(balanced, PlanRole::LiveStt),
            PlannedPlacement::Gpu
        );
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
