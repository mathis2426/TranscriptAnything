//! Model catalog, downloads with checksums, hardware detection.
//!
//! - [`catalog`] (lot 0.6): typed view of `models/catalog.json`.
//! - [`hardware`] (lot 2.1b): GPU / RAM / CPU / disk detection.
//! - [`memory`] (lot 2.1b): VRAM → RAM → SSD placement planner (pure).
//! - [`calibration`] (lot 2.1b): Léger / Équilibré / Qualité configurations.
//! - [`download`] (lot 2.1): resumable, checksummed downloads (host allow-list)
//!   and the local [`ModelStore`].
//! - [`extract`] (lot 2.1): safe extraction of downloaded model archives
//!   (`.tar.bz2`, `.tar.gz`, `.zip`).

pub mod calibration;
pub mod catalog;
pub mod download;
pub mod extract;
pub mod hardware;
pub mod memory;

pub use calibration::{CalibrationError, Configuration, Estimate, RoleChoice, Speed, Tier};
pub use catalog::{
    Accel, Catalog, CatalogError, ModelEntry, ModelFile, ModelKind, ModelSource, ModelStatus,
    ProfileKind, RUNTIME_GPU_BACKENDS, Requirements, Role, Runtime, SUPPORTED_CATALOG_VERSION,
};
pub use download::{
    CancelToken, DownloadError, Downloader, DownloaderConfig, Expected, FileReport, HostPolicy,
    ManifestArchive, ModelLocalStatus, ModelManifest, ModelReport, ModelState, ModelStore,
    Progress, ProgressPhase,
};
pub use extract::{ArchiveKind, extraction_cap};
pub use hardware::{
    Backend, ComputeCapability, DiskInfo, DiskKind, GpuInfo, GpuSource, GpuVendor, HardwareInfo,
};
pub use memory::{
    MemoryBudget, MemoryEstimate, ModelPlacement, ModelRequest, Phase, PhasedPlan, PlacementPlan,
    PlanRole, PlannedPlacement,
};
