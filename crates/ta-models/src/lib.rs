//! Model catalog, downloads with checksums, hardware detection.
//!
//! Phase 0 (lot 0.6) provides the catalog types that deserialize
//! `models/catalog.json`. Downloads and hardware detection come in lot 2.1.

pub mod catalog;

pub use catalog::{
    Accel, Catalog, CatalogError, ModelEntry, ModelFile, ModelKind, ModelSource, ModelStatus,
    ProfileKind, Requirements, Role, Runtime, SUPPORTED_CATALOG_VERSION,
};
