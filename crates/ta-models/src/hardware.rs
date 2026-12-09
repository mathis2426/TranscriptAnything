//! Hardware detection for calibration (doc 07 §2, ADR-017).
//!
//! Everything here is **best effort** and never panics: a machine without a
//! GPU (or with an unknown one) yields an empty [`HardwareInfo::gpus`] list and
//! the planner falls back to the CPU.
//!
//! | Platform | GPUs | Free VRAM |
//! |---|---|---|
//! | Windows | DXGI (`IDXGIFactory1::EnumAdapters1`), every vendor | NVML (NVIDIA), else `IDXGIAdapter3::QueryVideoMemoryInfo` |
//! | Linux | NVML (NVIDIA), sysfs `/sys/class/drm` (AMD, Intel) | NVML, `mem_info_vram_used` (amdgpu) |
//! | macOS | Apple Silicon: unified memory, Metal | unknown |
//!
//! No network access, no telemetry: only local system APIs are queried.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use crate::catalog::Accel as Backend;

const MB: u64 = 1024 * 1024;

/// Below this amount of dedicated memory an adapter is treated as an
/// integrated GPU sharing system RAM.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
const INTEGRATED_VRAM_THRESHOLD_MB: u64 = 1024;

/// Minimum VRAM for a discrete GPU to be worth offloading models to.
pub const MIN_USABLE_VRAM_MB: u64 = 2048;

/// GPU vendor, from the PCI vendor id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Other,
}

impl GpuVendor {
    /// Maps a PCI vendor id (`0x10DE`, `0x1002`, `0x8086`…).
    pub fn from_pci_id(id: u32) -> Self {
        match id {
            0x10DE => GpuVendor::Nvidia,
            0x1002 | 0x1022 => GpuVendor::Amd,
            0x8086 => GpuVendor::Intel,
            0x106B => GpuVendor::Apple,
            _ => GpuVendor::Other,
        }
    }

    /// Display name.
    pub fn label(self) -> &'static str {
        match self {
            GpuVendor::Nvidia => "NVIDIA",
            GpuVendor::Amd => "AMD",
            GpuVendor::Intel => "Intel",
            GpuVendor::Apple => "Apple",
            GpuVendor::Other => "autre",
        }
    }
}

/// Which API reported the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuSource {
    /// Windows DXGI.
    Dxgi,
    /// Windows DXGI, free memory refined by NVML.
    DxgiNvml,
    /// NVIDIA Management Library (Linux).
    Nvml,
    /// Linux `/sys/class/drm`.
    Sysfs,
    /// Apple Silicon (unified memory, inferred from the platform).
    AppleSilicon,
    /// Hand-written profile (tests, `--simulate`).
    Synthetic,
}

/// NVIDIA CUDA compute capability (`major.minor`), read through NVML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ComputeCapability {
    pub major: u32,
    pub minor: u32,
}

impl ComputeCapability {
    pub const fn new(major: u32, minor: u32) -> Self {
        ComputeCapability { major, minor }
    }

    /// Native bf16 arithmetic (Ampere, CC 8.0, and newer). Older cards make
    /// candle upcast bf16 weights to f32.
    pub fn supports_bf16(self) -> bool {
        self >= ComputeCapability::new(8, 0)
    }

    /// CUDA 13 dropped Maxwell, Pascal and Volta (CC < 7.5): such cards need
    /// the CUDA 12.x builds of the runtimes.
    pub fn needs_cuda12(self) -> bool {
        self < ComputeCapability::new(7, 5)
    }

    /// `"6.1"`.
    pub fn label(self) -> String {
        format!("{}.{}", self.major, self.minor)
    }
}

/// One graphics adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuInfo {
    pub vendor: GpuVendor,
    pub name: String,
    /// Dedicated VRAM (for unified memory: the share the GPU may use).
    pub vram_total_mb: u64,
    /// Free VRAM right now, when the driver exposes it.
    pub vram_free_mb: Option<u64>,
    /// The GPU shares system RAM (Apple Silicon, integrated GPU).
    pub unified_memory: bool,
    /// GPU backends usable with this adapter (never [`Backend::Cpu`]).
    pub backends: Vec<Backend>,
    pub source: GpuSource,
    /// CUDA compute capability (NVIDIA with NVML only; `null` otherwise).
    #[serde(default)]
    pub compute_capability: Option<ComputeCapability>,
}

impl GpuInfo {
    /// Whether models can reasonably be offloaded to this GPU.
    pub fn is_usable(&self) -> bool {
        !self.backends.is_empty()
            && (self.vram_total_mb >= MIN_USABLE_VRAM_MB || self.vendor == GpuVendor::Apple)
            && (!self.unified_memory || self.vendor == GpuVendor::Apple)
    }
}

/// Storage technology of the disk holding the models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskKind {
    Ssd,
    Hdd,
    Unknown,
}

/// Disk holding the models directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskInfo {
    pub path: PathBuf,
    pub mount_point: PathBuf,
    pub kind: DiskKind,
    pub total_mb: u64,
    pub available_mb: u64,
}

/// Snapshot of the machine's resources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareInfo {
    /// `std::env::consts::OS` (`windows`, `linux`, `macos`).
    pub os: String,
    /// `std::env::consts::ARCH`.
    pub arch: String,
    /// Usable and unusable adapters; empty without GPU.
    pub gpus: Vec<GpuInfo>,
    pub ram_total_mb: u64,
    pub ram_available_mb: u64,
    /// Physical cores (logical count when unknown).
    pub cpu_cores: u32,
    /// Logical cores (hardware threads).
    pub cpu_threads: u32,
    /// Disk of the models directory, when it could be identified.
    pub models_disk: Option<DiskInfo>,
    /// Detection diagnostics (missing driver, API failure…), in French.
    pub notes: Vec<String>,
}

impl HardwareInfo {
    /// Probes the machine. `models_dir` selects the disk to report (it does
    /// not need to exist yet: its nearest existing ancestor is used).
    pub fn detect(models_dir: Option<&Path>) -> Self {
        let mut notes = Vec::new();
        let (ram_total_mb, ram_available_mb) = detect_ram(&mut notes);
        let (cpu_cores, cpu_threads) = detect_cpu();
        let mut gpus = platform::detect_gpus(ram_total_mb, &mut notes);
        gpus.sort_by(|a, b| {
            b.is_usable()
                .cmp(&a.is_usable())
                .then(b.vram_total_mb.cmp(&a.vram_total_mb))
        });
        let models_disk = models_dir.and_then(|dir| detect_disk(dir, &mut notes));
        HardwareInfo {
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            gpus,
            ram_total_mb,
            ram_available_mb,
            cpu_cores,
            cpu_threads,
            models_disk,
            notes,
        }
    }

    /// Hand-written profile: an NVIDIA GPU (Ampere, CC 8.6) with `vram_mb`
    /// (none if `None`) of which ≈ 400 MB are taken by the desktop, and
    /// `ram_mb` of RAM of which 75 % is available. Used by tests and `hwinfo --simulate`.
    pub fn synthetic(vram_mb: Option<u64>, ram_mb: u64) -> Self {
        let gpus = vram_mb
            .filter(|&v| v > 0)
            .map(|vram| GpuInfo {
                vendor: GpuVendor::Nvidia,
                name: format!("GPU simulé {} Go", vram / 1024),
                vram_total_mb: vram,
                vram_free_mb: Some(vram.saturating_sub(400)),
                unified_memory: false,
                backends: vec![Backend::Cuda, Backend::Vulkan],
                source: GpuSource::Synthetic,
                // RTX 30xx-class (Ampere): bf16 supported.
                compute_capability: Some(ComputeCapability::new(8, 6)),
            })
            .into_iter()
            .collect();
        HardwareInfo {
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            gpus,
            ram_total_mb: ram_mb,
            ram_available_mb: ram_mb * 3 / 4,
            cpu_cores: 8,
            cpu_threads: 16,
            models_disk: None,
            notes: vec!["profil simulé".to_owned()],
        }
    }

    /// The GPU the planner should use: the usable one with the most VRAM.
    pub fn primary_gpu(&self) -> Option<&GpuInfo> {
        self.gpus
            .iter()
            .filter(|g| g.is_usable())
            .max_by_key(|g| g.vram_total_mb)
    }
}

fn detect_ram(notes: &mut Vec<String>) -> (u64, u64) {
    match sysinfo::System::new() {
        Ok(mut sys) => {
            sys.refresh_memory_specifics(sysinfo::MemoryRefreshKind::nothing().with_ram());
            let total = sys.total_memory() / MB;
            // Some platforms report 0 available: fall back to total.
            let available = match sys.available_memory() / MB {
                0 => total,
                n => n,
            };
            (total, available)
        }
        Err(e) => {
            notes.push(format!("RAM non détectée : {e}"));
            (0, 0)
        }
    }
}

fn detect_cpu() -> (u32, u32) {
    let threads = std::thread::available_parallelism()
        .map(|n| u32::try_from(n.get()).unwrap_or(u32::MAX))
        .unwrap_or(1);
    let cores = sysinfo::System::physical_core_count()
        .ok()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0)
        .unwrap_or(threads);
    (cores, threads)
}

/// Strips the Windows verbatim prefix (`\\?\`) so that canonical paths
/// compare with mount points such as `C:\`.
fn normalized(path: &Path) -> String {
    let s = path.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_owned()
    }
}

fn detect_disk(dir: &Path, notes: &mut Vec<String>) -> Option<DiskInfo> {
    let existing = dir.ancestors().find(|p| p.exists())?;
    let canonical = existing
        .canonicalize()
        .unwrap_or_else(|_| existing.to_path_buf());
    let target = normalized(&canonical);
    let disks = match sysinfo::Disks::new_with_refreshed_list_specifics(
        sysinfo::DiskRefreshKind::nothing()
            .with_kind()
            .with_storage(),
    ) {
        Ok(d) => d,
        Err(e) => {
            notes.push(format!("disques non détectés : {e}"));
            return None;
        }
    };
    let disk = disks
        .iter()
        .filter(|d| {
            let mount = normalized(d.mount_point());
            Path::new(&target).starts_with(Path::new(&mount))
        })
        .max_by_key(|d| d.mount_point().as_os_str().len())?;
    let kind = match disk.kind() {
        sysinfo::DiskKind::SSD => DiskKind::Ssd,
        sysinfo::DiskKind::HDD => DiskKind::Hdd,
        sysinfo::DiskKind::Unknown(_) => DiskKind::Unknown,
    };
    Some(DiskInfo {
        path: dir.to_path_buf(),
        mount_point: disk.mount_point().to_path_buf(),
        kind,
        total_mb: disk.total_space() / MB,
        available_mb: disk.available_space() / MB,
    })
}

/// Whether a shared library can be loaded (GPU runtime present).
#[cfg(any(windows, target_os = "linux"))]
fn library_loads(names: &[&str]) -> bool {
    names.iter().any(|name| {
        // SAFETY: loading a system GPU loader (Vulkan / CUDA driver) runs its
        // initialisation routines; these libraries are designed to be loaded
        // by any process and are unloaded immediately.
        unsafe { libloading::Library::new(*name) }.is_ok()
    })
}

/// An NVIDIA device seen by NVML.
#[cfg(any(windows, target_os = "linux"))]
struct NvmlDevice {
    name: String,
    total_mb: u64,
    free_mb: u64,
    compute_capability: Option<ComputeCapability>,
}

/// Adds a note for cards that need the CUDA 12.x builds.
#[cfg(any(windows, target_os = "linux"))]
fn note_old_architecture(name: &str, cc: Option<ComputeCapability>, notes: &mut Vec<String>) {
    if let Some(cc) = cc.filter(|cc| cc.needs_cuda12()) {
        notes.push(format!(
            "« {name} » : architecture ancienne (compute capability {}) — CUDA 13 ne la gère \
             plus, les bibliothèques CUDA 12.x seront nécessaires",
            cc.label()
        ));
    }
}

/// NVIDIA devices seen by NVML.
#[cfg(any(windows, target_os = "linux"))]
fn nvml_devices(notes: &mut Vec<String>) -> Option<Vec<NvmlDevice>> {
    use nvml_wrapper::Nvml;
    let nvml = Nvml::init().or_else(|first| {
        if cfg!(target_os = "linux") {
            Nvml::builder()
                .lib_path(std::ffi::OsStr::new("libnvidia-ml.so.1"))
                .init()
        } else {
            Err(first)
        }
    });
    let nvml = match nvml {
        Ok(n) => n,
        Err(e) => {
            notes.push(format!(
                "NVML indisponible ({e}) : pas de pilote NVIDIA ou pilote ancien"
            ));
            return None;
        }
    };
    let count = nvml.device_count().unwrap_or(0);
    let mut out = Vec::new();
    for index in 0..count {
        let Ok(device) = nvml.device_by_index(index) else {
            continue;
        };
        let name = device.name().unwrap_or_else(|_| "GPU NVIDIA".to_owned());
        let compute_capability = device.cuda_compute_capability().ok().and_then(|cc| {
            Some(ComputeCapability::new(
                u32::try_from(cc.major).ok()?,
                u32::try_from(cc.minor).ok()?,
            ))
        });
        note_old_architecture(&name, compute_capability, notes);
        match device.memory_info() {
            Ok(mem) => out.push(NvmlDevice {
                name,
                total_mb: mem.total / MB,
                free_mb: mem.free / MB,
                compute_capability,
            }),
            Err(e) => notes.push(format!("NVML : mémoire de « {name} » illisible ({e})")),
        }
    }
    Some(out)
}

#[cfg(windows)]
mod platform {
    use super::*;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
        DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory1,
    };
    use windows::core::Interface;

    /// Microsoft Basic Render Driver (software rasterizer).
    const MICROSOFT_VENDOR_ID: u32 = 0x1414;

    pub(super) fn detect_gpus(_ram_total_mb: u64, notes: &mut Vec<String>) -> Vec<GpuInfo> {
        let mut gpus = dxgi_adapters(notes);
        let vulkan = library_loads(&["vulkan-1.dll"]);
        let has_nvidia = gpus.iter().any(|g| g.vendor == GpuVendor::Nvidia);
        let nvml = if has_nvidia {
            nvml_devices(notes)
        } else {
            None
        };
        let cuda_driver = has_nvidia && (nvml.is_some() || library_loads(&["nvcuda.dll"]));
        let mut nvml = nvml.unwrap_or_default();
        let single_nvidia = gpus
            .iter()
            .filter(|g| g.vendor == GpuVendor::Nvidia)
            .count()
            == 1;
        for gpu in &mut gpus {
            if gpu.vendor == GpuVendor::Nvidia {
                // Match by name (DXGI and NVML both report the marketing name);
                // with a single NVIDIA card on both sides, they are the same.
                let by_name = nvml.iter().position(|d| d.name == gpu.name);
                let pos = by_name.or((single_nvidia && nvml.len() == 1).then_some(0));
                if let Some(pos) = pos {
                    let device = nvml.remove(pos);
                    gpu.vram_total_mb = gpu.vram_total_mb.max(device.total_mb);
                    gpu.vram_free_mb = Some(device.free_mb);
                    gpu.compute_capability = device.compute_capability;
                    gpu.source = GpuSource::DxgiNvml;
                }
                if cuda_driver {
                    gpu.backends.push(Backend::Cuda);
                }
            }
            if vulkan {
                gpu.backends.push(Backend::Vulkan);
            }
        }
        if !gpus.is_empty() && !vulkan {
            notes.push("chargeur Vulkan (vulkan-1.dll) introuvable".to_owned());
        }
        gpus
    }

    fn dxgi_adapters(notes: &mut Vec<String>) -> Vec<GpuInfo> {
        // SAFETY: plain COM calls on interfaces owned by this function; every
        // result is checked and the descriptor is a POD struct.
        let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
            Ok(f) => f,
            Err(e) => {
                notes.push(format!("DXGI indisponible : {e}"));
                return Vec::new();
            }
        };
        let mut gpus = Vec::new();
        // EnumAdapters1 fails with DXGI_ERROR_NOT_FOUND past the last adapter.
        for index in 0u32.. {
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
                break;
            };
            let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
                continue;
            };
            let software = desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
            if software || desc.VendorId == MICROSOFT_VENDOR_ID {
                continue;
            }
            let len = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..len])
                .trim()
                .to_owned();
            let dedicated = desc.DedicatedVideoMemory as u64 / MB;
            let vram_free_mb = adapter.cast::<IDXGIAdapter3>().ok().and_then(|a3| {
                let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                unsafe { a3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }
                    .ok()
                    .map(|()| info.Budget.saturating_sub(info.CurrentUsage) / MB)
            });
            gpus.push(GpuInfo {
                vendor: GpuVendor::from_pci_id(desc.VendorId),
                name,
                vram_total_mb: dedicated,
                vram_free_mb,
                unified_memory: dedicated < INTEGRATED_VRAM_THRESHOLD_MB,
                backends: Vec::new(),
                source: GpuSource::Dxgi,
                compute_capability: None,
            });
        }
        gpus
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::fs;

    pub(super) fn detect_gpus(_ram_total_mb: u64, notes: &mut Vec<String>) -> Vec<GpuInfo> {
        let vulkan = library_loads(&["libvulkan.so.1", "libvulkan.so"]);
        let mut gpus: Vec<GpuInfo> = Vec::new();
        let nvml = nvml_devices(notes);
        let nvml_ok = nvml.as_ref().is_some_and(|d| !d.is_empty());
        for device in nvml.unwrap_or_default() {
            let mut backends = vec![Backend::Cuda];
            if vulkan {
                backends.push(Backend::Vulkan);
            }
            gpus.push(GpuInfo {
                vendor: GpuVendor::Nvidia,
                name: device.name,
                vram_total_mb: device.total_mb,
                vram_free_mb: Some(device.free_mb),
                unified_memory: false,
                backends,
                source: GpuSource::Nvml,
                compute_capability: device.compute_capability,
            });
        }
        gpus.extend(sysfs_gpus(nvml_ok, vulkan));
        gpus
    }

    fn read_trimmed(path: &Path) -> Option<String> {
        fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
    }

    fn read_u64(path: &Path) -> Option<u64> {
        read_trimmed(path)?.parse().ok()
    }

    /// Cards under `/sys/class/drm` (`card0`, `card1`… without connectors).
    fn sysfs_gpus(skip_nvidia: bool, vulkan: bool) -> Vec<GpuInfo> {
        let Ok(entries) = fs::read_dir("/sys/class/drm") else {
            return Vec::new();
        };
        let mut cards: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|n| n.strip_prefix("card"))
                    .is_some_and(|rest| {
                        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
                    })
            })
            .collect();
        cards.sort();
        let mut gpus = Vec::new();
        for card in cards {
            let device = card.join("device");
            let Some(vendor_id) = read_trimmed(&device.join("vendor"))
                .and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok())
            else {
                continue;
            };
            let vendor = GpuVendor::from_pci_id(vendor_id);
            if vendor == GpuVendor::Nvidia && skip_nvidia {
                continue;
            }
            let total = read_u64(&device.join("mem_info_vram_total")).map(|b| b / MB);
            let used = read_u64(&device.join("mem_info_vram_used")).map(|b| b / MB);
            let card_name = card
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let name = read_trimmed(&device.join("product_name"))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("GPU {} ({card_name})", vendor.label()));
            let vram_total_mb = total.unwrap_or(0);
            gpus.push(GpuInfo {
                vendor,
                name,
                vram_total_mb,
                vram_free_mb: total.zip(used).map(|(t, u)| t.saturating_sub(u)),
                unified_memory: vram_total_mb < INTEGRATED_VRAM_THRESHOLD_MB,
                backends: if vulkan {
                    vec![Backend::Vulkan]
                } else {
                    Vec::new()
                },
                source: GpuSource::Sysfs,
                compute_capability: None,
            });
        }
        gpus
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    pub(super) fn detect_gpus(ram_total_mb: u64, _notes: &mut Vec<String>) -> Vec<GpuInfo> {
        if !cfg!(target_arch = "aarch64") {
            // Intel Macs: Metal works but offers little for these models.
            return Vec::new();
        }
        // Metal's recommendedMaxWorkingSetSize is about 2/3 of the RAM on
        // small machines and 3/4 above 36 GB (approximation, not queried).
        let share = if ram_total_mb > 36 * 1024 {
            ram_total_mb * 3 / 4
        } else {
            ram_total_mb * 2 / 3
        };
        vec![GpuInfo {
            vendor: GpuVendor::Apple,
            name: "Apple Silicon (mémoire unifiée)".to_owned(),
            vram_total_mb: share,
            vram_free_mb: None,
            unified_memory: true,
            backends: vec![Backend::Metal],
            source: GpuSource::AppleSilicon,
            compute_capability: None,
        }]
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod platform {
    use super::*;

    pub(super) fn detect_gpus(_ram_total_mb: u64, notes: &mut Vec<String>) -> Vec<GpuInfo> {
        notes.push("détection GPU non prise en charge sur cette plateforme".to_owned());
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_ids() {
        assert_eq!(GpuVendor::from_pci_id(0x10DE), GpuVendor::Nvidia);
        assert_eq!(GpuVendor::from_pci_id(0x1002), GpuVendor::Amd);
        assert_eq!(GpuVendor::from_pci_id(0x8086), GpuVendor::Intel);
        assert_eq!(GpuVendor::from_pci_id(0x1234), GpuVendor::Other);
    }

    #[test]
    fn detect_never_panics_and_reports_ram() {
        let dir = std::env::temp_dir().join("ta-models-hwinfo-test/does/not/exist");
        let hw = HardwareInfo::detect(Some(&dir));
        assert!(hw.cpu_threads >= 1);
        assert!(hw.cpu_cores >= 1);
        assert!(hw.ram_available_mb <= hw.ram_total_mb.max(hw.ram_available_mb));
        // A GPU list (possibly empty) is always returned and sorted usable-first.
        if let (Some(first), Some(primary)) = (hw.gpus.first(), hw.primary_gpu()) {
            assert!(first.is_usable());
            assert!(primary.vram_total_mb >= MIN_USABLE_VRAM_MB || primary.unified_memory);
        }
        for gpu in &hw.gpus {
            assert!(!gpu.backends.contains(&Backend::Cpu));
        }
    }

    #[test]
    fn synthetic_profiles() {
        let hw = HardwareInfo::synthetic(Some(8192), 16384);
        let gpu = hw.primary_gpu().expect("synthetic GPU");
        assert_eq!(gpu.vram_total_mb, 8192);
        assert_eq!(gpu.vram_free_mb, Some(7792));
        assert_eq!(hw.ram_available_mb, 12288);
        assert!(HardwareInfo::synthetic(None, 8192).primary_gpu().is_none());
        assert!(HardwareInfo::synthetic(Some(0), 8192).gpus.is_empty());
    }

    #[test]
    fn integrated_and_backendless_gpus_are_not_usable() {
        let mut gpu = HardwareInfo::synthetic(Some(8192), 16384).gpus.remove(0);
        assert!(gpu.is_usable());
        gpu.backends.clear();
        assert!(!gpu.is_usable());
        let igpu = GpuInfo {
            vendor: GpuVendor::Intel,
            name: "Intel UHD".into(),
            vram_total_mb: 128,
            vram_free_mb: None,
            unified_memory: true,
            backends: vec![Backend::Vulkan],
            source: GpuSource::Dxgi,
            compute_capability: None,
        };
        assert!(!igpu.is_usable());
    }

    #[test]
    fn compute_capability_rules() {
        let pascal = ComputeCapability::new(6, 1);
        let turing = ComputeCapability::new(7, 5);
        let ampere = ComputeCapability::new(8, 6);
        assert!(!pascal.supports_bf16() && !turing.supports_bf16());
        assert!(ampere.supports_bf16() && ComputeCapability::new(8, 0).supports_bf16());
        assert!(pascal.needs_cuda12() && ComputeCapability::new(7, 0).needs_cuda12());
        assert!(!turing.needs_cuda12() && !ampere.needs_cuda12());
        assert_eq!(pascal.label(), "6.1");
        assert!(ComputeCapability::new(10, 0) > ComputeCapability::new(9, 9));
        // Older reports without the field still deserialize.
        let mut json = serde_json::to_value(HardwareInfo::synthetic(Some(8192), 8192)).unwrap();
        json["gpus"][0]
            .as_object_mut()
            .unwrap()
            .remove("compute_capability");
        let hw: HardwareInfo = serde_json::from_value(json).unwrap();
        assert_eq!(hw.gpus[0].compute_capability, None);
    }

    #[test]
    fn verbatim_prefix_is_stripped() {
        let n = normalized(Path::new(r"\\?\C:\Users\x"));
        assert!(n.ends_with(r"C:\Users\x") || n.ends_with(r"c:\users\x"));
        assert!(!n.starts_with(r"\\?\"));
    }
}
