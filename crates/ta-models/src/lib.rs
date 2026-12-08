//! Model catalog, downloads with checksums, hardware detection.
//!
//! - [`catalog`] (lot 0.6): typed view of `models/catalog.json`.
//! - [`hardware`] (lot 2.1b): GPU / RAM / CPU / disk detection.
//! - [`memory`] (lot 2.1b): VRAM → RAM → SSD placement planner (pure).
//! - [`calibration`] (lot 2.1b): Léger / Équilibré / Qualité configurations.
//!
//! Downloads with checksums come in lot 2.1.

pub mod calibration;
pub mod catalog;
pub mod hardware;
pub mod memory;

pub use calibration::{CalibrationError, Configuration, Estimate, RoleChoice, Speed, Tier};
pub use catalog::{
    Accel, Catalog, CatalogError, ModelEntry, ModelFile, ModelKind, ModelSource, ModelStatus,
    ProfileKind, Requirements, Role, Runtime, SUPPORTED_CATALOG_VERSION,
};
pub use hardware::{Backend, DiskInfo, DiskKind, GpuInfo, GpuSource, GpuVendor, HardwareInfo};
pub use memory::{
    MemoryBudget, MemoryEstimate, ModelPlacement, ModelRequest, Phase, PhasedPlan, PlacementPlan,
    PlanRole, PlannedPlacement,
};
