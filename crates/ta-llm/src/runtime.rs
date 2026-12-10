//! Where the llama-server binary comes from (ADR-006, ADR-010): the official
//! release of `ggml-org/llama.cpp` on GitHub, pinned to one build, downloaded
//! on demand when the user clicks « Télécharger » (the app ships without it).
//!
//! | Variant | Assets of release [`LLAMA_CPP_TAG`] | Used by |
//! |---|---|---|
//! | [`RuntimeVariant::WindowsCuda12`] | `llama-<tag>-bin-win-cuda-12.4-x64.zip` (+ `cudart-llama-bin-win-cuda-12.4-x64.zip` when the CUDA 12 runtime DLLs are not next to the app) | GPU build of the app (NVIDIA) |
//! | [`RuntimeVariant::WindowsVulkan`] | `llama-<tag>-bin-win-vulkan-x64.zip` | regular Windows build: Vulkan GPUs (NVIDIA, AMD, Intel), CPU otherwise |
//! | [`RuntimeVariant::LinuxX64`] | `llama-<tag>-bin-ubuntu-x64.tar.gz` | development (CPU) |
//! | [`RuntimeVariant::MacArm64`] / [`RuntimeVariant::MacX64`] | `llama-<tag>-bin-macos-<arch>.tar.gz` | development (Metal / CPU) |
//!
//! Every Windows zip of a release also holds the CPU backend and
//! `llama-server.exe` (the release job injects the `win-cpu` build into each
//! backend zip), and ggml loads its backends dynamically: a backend whose
//! driver is missing is skipped and llama-server runs on the CPU.
//!
//! Licence: MIT (llama.cpp and ggml). The CUDA runtime DLLs of the `cudart`
//! zip are NVIDIA redistributables (CUDA EULA, Attachment A), as the ones the
//! GPU installer already bundles.
//!
//! Checksums: llama.cpp publishes no checksum file, and the GitHub release
//! digests could not be read from the development environment, so
//! [`RuntimeAsset::sha256`] is `None` for now (the download is then
//! "unpinned", like a catalog model without checksum, and the app says so).
//! Fill them in when a maintainer has fetched the assets once.

use std::path::{Path, PathBuf};

/// Pinned llama.cpp release (tag `b<build>`). Some tags have no published
/// release (its build failed upstream): the CI job `licenses` checks that
/// the Windows assets of this tag can be downloaded.
pub const LLAMA_CPP_TAG: &str = "b13115";

/// Base URL of the release assets.
pub fn release_base(tag: &str) -> String {
    format!("https://github.com/ggml-org/llama.cpp/releases/download/{tag}")
}

/// Human page of the release.
pub fn release_page(tag: &str) -> String {
    format!("https://github.com/ggml-org/llama.cpp/releases/tag/{tag}")
}

/// Build of llama-server to download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeVariant {
    /// NVIDIA GPU through CUDA 12 (Windows x64).
    WindowsCuda12,
    /// Vulkan GPU, CPU fallback (Windows x64).
    WindowsVulkan,
    /// CPU (Linux x64, development).
    LinuxX64,
    /// Metal (Apple Silicon, development).
    MacArm64,
    /// CPU (Intel Mac, development).
    MacX64,
}

impl RuntimeVariant {
    /// Variant for `os` / `arch` (`std::env::consts` values). `cuda`: the app
    /// itself is the CUDA (GPU) build. `None` when llama.cpp publishes no
    /// suitable build.
    pub fn for_platform(os: &str, arch: &str, cuda: bool) -> Option<Self> {
        match (os, arch) {
            ("windows", "x86_64") if cuda => Some(Self::WindowsCuda12),
            ("windows", "x86_64") => Some(Self::WindowsVulkan),
            ("linux", "x86_64") => Some(Self::LinuxX64),
            ("macos", "aarch64") => Some(Self::MacArm64),
            ("macos", "x86_64") => Some(Self::MacX64),
            _ => None,
        }
    }

    /// Variant for the running platform.
    pub fn current(cuda: bool) -> Option<Self> {
        Self::for_platform(std::env::consts::OS, std::env::consts::ARCH, cuda)
    }

    /// Short French label for the UI.
    pub fn label(self) -> &'static str {
        match self {
            Self::WindowsCuda12 => "Windows, carte graphique NVIDIA (CUDA 12)",
            Self::WindowsVulkan => "Windows, carte graphique Vulkan ou processeur",
            Self::LinuxX64 => "Linux x64, processeur",
            Self::MacArm64 => "macOS Apple Silicon (Metal)",
            Self::MacX64 => "macOS Intel, processeur",
        }
    }

    /// Whether this build can offload layers to a GPU.
    pub fn has_gpu_backend(self) -> bool {
        matches!(
            self,
            Self::WindowsCuda12 | Self::WindowsVulkan | Self::MacArm64
        )
    }

    /// File name of the main asset in release `tag`.
    pub fn asset(self, tag: &str) -> String {
        match self {
            Self::WindowsCuda12 => format!("llama-{tag}-bin-win-cuda-12.4-x64.zip"),
            Self::WindowsVulkan => format!("llama-{tag}-bin-win-vulkan-x64.zip"),
            Self::LinuxX64 => format!("llama-{tag}-bin-ubuntu-x64.tar.gz"),
            Self::MacArm64 => format!("llama-{tag}-bin-macos-arm64.tar.gz"),
            Self::MacX64 => format!("llama-{tag}-bin-macos-x64.tar.gz"),
        }
    }

    /// Indicative size of the main asset, in MB (shown before downloading;
    /// the real size comes from the server).
    fn est_mb(self) -> u64 {
        match self {
            Self::WindowsCuda12 => 200,
            Self::WindowsVulkan => 40,
            Self::LinuxX64 | Self::MacArm64 | Self::MacX64 => 30,
        }
    }
}

/// CUDA 12 runtime DLLs llama-server needs (`ggml-cuda.dll` imports them).
pub const CUDA12_RUNTIME_DLLS: [&str; 3] =
    ["cudart64_12.dll", "cublas64_12.dll", "cublasLt64_12.dll"];

/// Asset with the CUDA 12.4 runtime DLLs (no tag in its name).
pub const CUDART_ASSET: &str = "cudart-llama-bin-win-cuda-12.4-x64.zip";
/// Indicative size of [`CUDART_ASSET`], in MB.
const CUDART_EST_MB: u64 = 400;

/// One file to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeAsset {
    /// File name, also the name it is saved under.
    pub file: String,
    pub url: String,
    /// Lower-case hex SHA-256 when pinned (see the module docs).
    pub sha256: Option<String>,
    pub est_mb: u64,
}

/// What to download for `variant` from release `tag`. `need_cudart`: the
/// CUDA runtime DLLs are not available next to the app (the GPU installer
/// bundles CUDA 12 DLLs; llama.cpp's CUDA 12.4 build works with them).
pub fn assets(variant: RuntimeVariant, tag: &str, need_cudart: bool) -> Vec<RuntimeAsset> {
    let base = release_base(tag);
    let asset = |file: String, est_mb: u64| RuntimeAsset {
        url: format!("{base}/{file}"),
        file,
        sha256: None,
        est_mb,
    };
    let mut out = vec![asset(variant.asset(tag), variant.est_mb())];
    if variant == RuntimeVariant::WindowsCuda12 && need_cudart {
        out.push(asset(CUDART_ASSET.to_owned(), CUDART_EST_MB));
    }
    out
}

/// Executable name of llama-server on this platform.
pub fn server_exe_name() -> String {
    format!("llama-server{}", std::env::consts::EXE_SUFFIX)
}

/// Finds llama-server under `dir`: at its root (Windows zips are flat) or
/// one folder down (`llama-<tag>/` in the Linux and macOS archives).
pub fn find_server(dir: &Path) -> Option<PathBuf> {
    let exe = server_exe_name();
    let direct = dir.join(&exe);
    if direct.is_file() {
        return Some(direct);
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subdirs.sort();
    subdirs
        .into_iter()
        .map(|d| d.join(&exe))
        .find(|p| p.is_file())
}

/// Whether every CUDA 12 runtime DLL is in `dir`.
pub fn has_cuda12_runtime(dir: &Path) -> bool {
    CUDA12_RUNTIME_DLLS.iter().all(|f| dir.join(f).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants_per_platform() {
        use RuntimeVariant::*;
        assert_eq!(
            RuntimeVariant::for_platform("windows", "x86_64", true),
            Some(WindowsCuda12)
        );
        assert_eq!(
            RuntimeVariant::for_platform("windows", "x86_64", false),
            Some(WindowsVulkan)
        );
        assert_eq!(
            RuntimeVariant::for_platform("linux", "x86_64", false),
            Some(LinuxX64)
        );
        assert_eq!(
            RuntimeVariant::for_platform("macos", "aarch64", false),
            Some(MacArm64)
        );
        assert_eq!(
            RuntimeVariant::for_platform("windows", "aarch64", false),
            None
        );
        assert!(WindowsVulkan.has_gpu_backend() && !LinuxX64.has_gpu_backend());
    }

    #[test]
    fn assets_point_to_the_pinned_official_release() {
        let a = assets(RuntimeVariant::WindowsCuda12, LLAMA_CPP_TAG, true);
        assert_eq!(a.len(), 2);
        assert_eq!(
            a[0].url,
            format!(
                "https://github.com/ggml-org/llama.cpp/releases/download/{LLAMA_CPP_TAG}/llama-{LLAMA_CPP_TAG}-bin-win-cuda-12.4-x64.zip"
            )
        );
        assert_eq!(a[1].file, CUDART_ASSET);
        assert!(
            a[1].url
                .ends_with(&format!("/{LLAMA_CPP_TAG}/{CUDART_ASSET}"))
        );
        // DLLs already next to the app: only llama.cpp itself.
        assert_eq!(assets(RuntimeVariant::WindowsCuda12, "b1", false).len(), 1);
        assert_eq!(assets(RuntimeVariant::WindowsVulkan, "b1", true).len(), 1);
        let linux = assets(RuntimeVariant::LinuxX64, "b1", false);
        assert_eq!(linux[0].file, "llama-b1-bin-ubuntu-x64.tar.gz");
        assert!(LLAMA_CPP_TAG.starts_with('b') && LLAMA_CPP_TAG[1..].parse::<u32>().is_ok());
    }

    #[test]
    fn server_is_found_flat_or_one_folder_down() {
        let dir = std::env::temp_dir().join(format!("ta-llm-runtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("llama-b1")).unwrap();
        assert_eq!(find_server(&dir), None);
        let nested = dir.join("llama-b1").join(server_exe_name());
        std::fs::write(&nested, b"x").unwrap();
        assert_eq!(find_server(&dir), Some(nested));
        let flat = dir.join(server_exe_name());
        std::fs::write(&flat, b"x").unwrap();
        assert_eq!(find_server(&dir), Some(flat));
        assert!(!has_cuda12_runtime(&dir));
        for f in CUDA12_RUNTIME_DLLS {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        assert!(has_cuda12_runtime(&dir));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
