//! GPU facts for component selection, read without admin rights: adapters
//! and driver versions from DXGI, Vulkan loader presence, and (only when a
//! CUDA offer is possible at all) the CUDA driver version and compute
//! capability from `nvcuda.dll`. Selection itself is pure (`meets`).

use super::manifest::{compare_versions, Requires};
use serde::Serialize;
use std::cmp::Ordering;

pub const NVIDIA: u32 = 0x10DE;
pub const AMD: u32 = 0x1002;
pub const INTEL: u32 = 0x8086;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Adapter {
    pub vendor_id: u32,
    pub name: String,
    /// Driver version in the vendor's own numbering ("621.24" on NVIDIA),
    /// else the raw Windows driver version ("32.0.101.6083").
    pub driver: Option<String>,
    pub vram_mb: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Gpu {
    /// Hardware adapters only (DXGI software adapters are left out).
    pub adapters: Vec<Adapter>,
    pub vulkan: bool,
    /// Compute capability of CUDA device 0, e.g. (12, 0). Read only on demand.
    pub compute_capability: Option<(i32, i32)>,
}

pub fn vendor_name(id: u32) -> &'static str {
    match id {
        NVIDIA => "nvidia",
        AMD => "amd",
        INTEL => "intel",
        _ => "other",
    }
}

/// NVIDIA's version from the Windows driver version: 32.0.16.2124 -> 621.24
/// (last digit of the third part and the fourth part, as five digits).
pub fn nvidia_driver(raw: [u16; 4]) -> String {
    let n = (raw[2] as u32 % 10) * 10_000 + raw[3] as u32;
    format!("{}.{:02}", n / 100, n % 100)
}

/// Does this machine meet `req`? `Err` carries the reason in one sentence.
pub fn meets(req: &Requires, gpu: &Gpu) -> Result<(), String> {
    if req.vulkan && !gpu.vulkan {
        return Err(
            "No Vulkan driver was found. Install the current driver for your graphics card.".into(),
        );
    }
    let Some(vendor) = req.gpu_vendor.as_deref() else {
        return Ok(());
    };
    let adapter = gpu
        .adapters
        .iter()
        .find(|a| vendor_name(a.vendor_id) == vendor)
        .ok_or_else(|| format!("Needs a {vendor} graphics card."))?;
    if let Some(min) = req.min_driver.as_deref() {
        let ok = adapter
            .driver
            .as_deref()
            .is_some_and(|d| compare_versions(d, min) != Ordering::Less);
        if !ok {
            return Err(format!("Needs driver {min} or newer."));
        }
    }
    if let Some(min) = req.min_compute_capability.as_deref() {
        let ok = gpu
            .compute_capability
            .is_some_and(|(a, b)| compare_versions(&format!("{a}.{b}"), min) != Ordering::Less);
        if !ok {
            return Err(format!(
                "Needs a card with compute capability {min} or higher."
            ));
        }
    }
    Ok(())
}

/// Everything but the compute capability (that needs the CUDA driver loaded).
pub fn detect() -> Gpu {
    Gpu {
        adapters: sys::adapters(),
        vulkan: sys::vulkan_present(),
        compute_capability: None,
    }
}

/// Loads `nvcuda.dll` into this process; call only when a CUDA offer is
/// otherwise possible.
pub fn compute_capability() -> Option<(i32, i32)> {
    sys::cuda_compute_capability()
}

#[cfg(windows)]
mod sys {
    use super::{nvidia_driver, Adapter, NVIDIA};
    use windows::core::{s, Interface};
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIDevice, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};

    pub fn adapters() -> Vec<Adapter> {
        let mut out = Vec::new();
        // SAFETY: plain DXGI enumeration; every out value is owned by `windows`.
        unsafe {
            let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
                return out;
            };
            let mut i = 0;
            while let Ok(a) = factory.EnumAdapters1(i) {
                i += 1;
                let Ok(d) = a.GetDesc1() else { continue };
                if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    continue;
                }
                let len = d.Description.iter().position(|&c| c == 0).unwrap_or(128);
                let raw = a.CheckInterfaceSupport(&IDXGIDevice::IID).ok().map(|v| {
                    let v = v as u64;
                    [
                        (v >> 48) as u16,
                        (v >> 32) as u16,
                        (v >> 16) as u16,
                        v as u16,
                    ]
                });
                out.push(Adapter {
                    vendor_id: d.VendorId,
                    name: String::from_utf16_lossy(&d.Description[..len]),
                    driver: raw.map(|r| {
                        if d.VendorId == NVIDIA {
                            nvidia_driver(r)
                        } else {
                            format!("{}.{}.{}.{}", r[0], r[1], r[2], r[3])
                        }
                    }),
                    vram_mb: d.DedicatedVideoMemory as u64 / (1024 * 1024),
                });
            }
        }
        out
    }

    /// The loader file, not a device: a GPU without a Vulkan driver still
    /// fails at the engine self-test with the engine's own message.
    pub fn vulkan_present() -> bool {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        std::path::Path::new(&root)
            .join("System32")
            .join("vulkan-1.dll")
            .is_file()
    }

    pub fn cuda_compute_capability() -> Option<(i32, i32)> {
        type Init = unsafe extern "system" fn(u32) -> i32;
        type DeviceGet = unsafe extern "system" fn(*mut i32, i32) -> i32;
        type Attr = unsafe extern "system" fn(*mut i32, i32, i32) -> i32;
        // CU_DEVICE_ATTRIBUTE_COMPUTE_CAPABILITY_MAJOR / _MINOR
        const MAJOR: i32 = 75;
        const MINOR: i32 = 76;
        // SAFETY: documented CUDA driver API signatures; the library stays loaded.
        unsafe {
            let lib = LoadLibraryA(s!("nvcuda.dll")).ok()?;
            let init: Init = std::mem::transmute(GetProcAddress(lib, s!("cuInit"))?);
            let get: DeviceGet = std::mem::transmute(GetProcAddress(lib, s!("cuDeviceGet"))?);
            let attr: Attr = std::mem::transmute(GetProcAddress(lib, s!("cuDeviceGetAttribute"))?);
            if init(0) != 0 {
                return None;
            }
            let mut dev = 0;
            if get(&mut dev, 0) != 0 {
                return None;
            }
            let (mut major, mut minor) = (0, 0);
            if attr(&mut major, MAJOR, dev) != 0 || attr(&mut minor, MINOR, dev) != 0 {
                return None;
            }
            Some((major, minor))
        }
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn adapters() -> Vec<super::Adapter> {
        Vec::new()
    }
    pub fn vulkan_present() -> bool {
        false
    }
    pub fn cuda_compute_capability() -> Option<(i32, i32)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nvidia(driver: &str) -> Adapter {
        Adapter {
            vendor_id: NVIDIA,
            name: "NVIDIA GeForce RTX 5070 Ti".into(),
            driver: Some(driver.into()),
            vram_mb: 16_000,
        }
    }

    fn cuda_req() -> Requires {
        Requires {
            vulkan: false,
            gpu_vendor: Some("nvidia".into()),
            min_driver: Some("580".into()),
            min_compute_capability: Some("7.5".into()),
        }
    }

    #[test]
    fn nvidia_driver_numbering() {
        assert_eq!(nvidia_driver([32, 0, 16, 2124]), "621.24");
        assert_eq!(nvidia_driver([32, 0, 15, 6094]), "560.94");
        assert_eq!(nvidia_driver([31, 0, 15, 8005]), "580.05");
    }

    #[test]
    fn cuda_offer_needs_vendor_driver_and_capability() {
        let ok = Gpu {
            adapters: vec![nvidia("621.24")],
            vulkan: true,
            compute_capability: Some((12, 0)),
        };
        assert!(meets(&cuda_req(), &ok).is_ok());

        let old_driver = Gpu {
            adapters: vec![nvidia("560.94")],
            ..ok.clone()
        };
        assert!(meets(&cuda_req(), &old_driver).unwrap_err().contains("580"));

        let pascal = Gpu {
            compute_capability: Some((6, 1)),
            ..ok.clone()
        };
        assert!(meets(&cuda_req(), &pascal).unwrap_err().contains("7.5"));

        let unknown_cc = Gpu {
            compute_capability: None,
            ..ok.clone()
        };
        assert!(meets(&cuda_req(), &unknown_cc).is_err());

        let amd = Gpu {
            adapters: vec![Adapter {
                vendor_id: AMD,
                name: "AMD Radeon RX 7800 XT".into(),
                driver: Some("32.0.12011.1036".into()),
                vram_mb: 16_000,
            }],
            vulkan: true,
            compute_capability: None,
        };
        assert!(meets(&cuda_req(), &amd).unwrap_err().contains("nvidia"));
    }

    #[test]
    fn laptop_with_intel_and_nvidia_finds_the_nvidia_card() {
        let gpu = Gpu {
            adapters: vec![
                Adapter {
                    vendor_id: INTEL,
                    name: "Intel Arc Pro 140T".into(),
                    driver: Some("32.0.101.6083".into()),
                    vram_mb: 128,
                },
                nvidia("621.24"),
            ],
            vulkan: true,
            compute_capability: Some((8, 9)),
        };
        assert!(meets(&cuda_req(), &gpu).is_ok());
    }

    #[test]
    fn vulkan_engine_needs_the_loader_only() {
        let req = Requires {
            vulkan: true,
            ..Requires::default()
        };
        let none = Gpu::default();
        assert!(meets(&req, &none).unwrap_err().contains("Vulkan"));
        let any = Gpu {
            vulkan: true,
            ..Gpu::default()
        };
        assert!(meets(&req, &any).is_ok());
    }

    /// Real machine: prints what DXGI and the CUDA driver report.
    /// `cargo test updater::gpu -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the real GPU; run by hand"]
    fn real_gpu() {
        let mut g = detect();
        g.compute_capability = compute_capability();
        println!("{g:#?}");
    }
}
