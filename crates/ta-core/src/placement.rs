//! How a model is launched on the machine (doc 07): the contract between the
//! memory planner (`ta-models`) and the engine launchers (`ta-llm`, `ta-asr`).

use serde::{Deserialize, Serialize};

/// Where the model weights live when the model is launched.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Placement {
    /// Every layer in VRAM.
    Gpu,
    /// The first `gpu_layers` layers in VRAM, the rest in RAM (llama.cpp `-ngl N`).
    Hybrid { gpu_layers: u32 },
    /// Everything in RAM, CPU inference.
    #[default]
    Cpu,
    /// CPU inference with weights memory-mapped from the SSD and paged in on
    /// demand, for models larger than the RAM. Deferred jobs only.
    CpuMmap,
}

impl Placement {
    /// Parses `gpu`, `hybrid:N`, `cpu` or `mmap` (CLI and lab syntax).
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "gpu" => Some(Placement::Gpu),
            "cpu" => Some(Placement::Cpu),
            "mmap" | "cpu-mmap" => Some(Placement::CpuMmap),
            _ => s
                .strip_prefix("hybrid:")
                .and_then(|n| n.parse().ok())
                .map(|gpu_layers| Placement::Hybrid { gpu_layers }),
        }
    }

    /// Whether the model uses the GPU at all.
    pub fn uses_gpu(self) -> bool {
        matches!(self, Placement::Gpu | Placement::Hybrid { .. })
    }
}

/// Mixture-of-Experts offload: expert weights in RAM, the rest per [`Placement`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "layers", rename_all = "snake_case")]
pub enum MoeOffload {
    #[default]
    None,
    /// All expert weights in RAM (`--cpu-moe`).
    AllExperts,
    /// Expert weights of the first N layers in RAM (`--n-cpu-moe N`).
    FirstLayers(u32),
}

/// A complete launch decision for one model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LaunchPlacement {
    pub placement: Placement,
    pub moe: MoeOffload,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_lab_syntax() {
        assert_eq!(Placement::parse("gpu"), Some(Placement::Gpu));
        assert_eq!(
            Placement::parse("hybrid:24"),
            Some(Placement::Hybrid { gpu_layers: 24 })
        );
        assert_eq!(Placement::parse("mmap"), Some(Placement::CpuMmap));
        assert_eq!(Placement::parse("hybrid:x"), None);
    }

    #[test]
    fn json_shape() {
        let p = LaunchPlacement {
            placement: Placement::Hybrid { gpu_layers: 40 },
            moe: MoeOffload::FirstLayers(35),
        };
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(
            json,
            r#"{"placement":{"kind":"hybrid","gpu_layers":40},"moe":{"kind":"first_layers","layers":35}}"#
        );
        assert_eq!(serde_json::from_str::<LaunchPlacement>(&json).unwrap(), p);
    }
}
