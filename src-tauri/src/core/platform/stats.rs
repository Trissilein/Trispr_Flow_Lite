//! `system_stats` on Windows, only when asked: DXGI through its vtable (no
//! `windows` crate in core), GPU memory counters by their English names (a
//! German Windows works too), the private working set of the process tree.

use super::windows::wide;
use super::{descendants, gpu_luid, pdh_pid, private_bytes, GpuAdapter, ProcessStats, SystemStats};
use std::ffi::c_void;
use std::time::Instant;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{CloseHandle, FreeLibrary, GetLastError};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_MORE_DATA,
};
use windows_sys::Win32::System::ProcessStatus::K32QueryWorkingSet;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
};

const MB: f64 = 1024.0 * 1024.0;

/// (pid, parent pid, exe name) of every process.
fn processes() -> Vec<(u32, u32, String)> {
    let mut out = Vec::new();
    // SAFETY: Toolhelp snapshot with a sized entry; the handle is closed.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return out;
        }
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(260);
            out.push((
                e.th32ProcessID,
                e.th32ParentProcessID,
                String::from_utf16_lossy(&e.szExeFile[..len]),
            ));
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

/// Private working set in bytes: pages of the working set without the
/// shared bit (`QueryWorkingSet`; the WMI figure is 0 for WebView2).
fn private_working_set(pid: u32) -> Option<u64> {
    // SAFETY: the buffer is sized by the call itself; the handle is closed.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf: Vec<usize> = vec![0; 1 + 32 * 1024];
        let result = loop {
            let bytes = (buf.len() * std::mem::size_of::<usize>()) as u32;
            if K32QueryWorkingSet(h, buf.as_mut_ptr().cast(), bytes) != 0 {
                let n = buf[0].min(buf.len() - 1);
                break Some(private_bytes(&buf[1..=n]));
            }
            // ERROR_BAD_LENGTH: buf[0] holds the entry count now.
            if GetLastError() != 24 || buf[0] < buf.len() {
                break None;
            }
            buf.resize(buf[0] + buf[0] / 8 + 1024, 0);
        };
        CloseHandle(h);
        result
    }
}

#[repr(C)]
struct AdapterDesc1 {
    description: [u16; 128],
    vendor_id: u32,
    device_id: u32,
    sub_sys_id: u32,
    revision: u32,
    dedicated_video_memory: usize,
    dedicated_system_memory: usize,
    shared_system_memory: usize,
    luid_low: u32,
    luid_high: i32,
    flags: u32,
}

const IID_IDXGI_FACTORY1: GUID = GUID::from_u128(0x770aae78_f26f_4dba_a829_253c83d1b387);
const IID_IDXGI_DEVICE: GUID = GUID::from_u128(0x54ec77fa_1377_44e6_8c32_88fd5f44c84c);
const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;
// vtable slots: IUnknown 0..2, IDXGIObject 3..6, IDXGIFactory 7..11,
// IDXGIFactory1::EnumAdapters1 12; IDXGIAdapter::CheckInterfaceSupport 9,
// IDXGIAdapter1::GetDesc1 10.
const RELEASE: usize = 2;
const ENUM_ADAPTERS1: usize = 12;
const CHECK_INTERFACE: usize = 9;
const GET_DESC1: usize = 10;

/// Function pointer `slot` of a COM object's vtable.
unsafe fn slot(obj: *mut c_void, i: usize) -> usize {
    *(*(obj as *const *const usize)).add(i)
}

unsafe fn release(obj: *mut c_void) {
    let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(slot(obj, RELEASE));
    f(obj);
}

/// A Windows library from System32 only: a bare name would look in the
/// program's own folder first, where a copy planted by someone else wins.
unsafe fn system_library(name: &str) -> *mut c_void {
    LoadLibraryExW(
        wide(name).as_ptr(),
        std::ptr::null_mut(),
        LOAD_LIBRARY_SEARCH_SYSTEM32,
    )
}

/// Hardware graphics adapters (DXGI, software adapters left out).
pub fn gpu_adapters() -> Vec<GpuAdapter> {
    let mut out = Vec::new();
    // SAFETY: documented DXGI entry point and vtable layout; every object
    // is released and the library freed afterwards.
    unsafe {
        let lib = system_library("dxgi.dll");
        if lib.is_null() {
            return out;
        }
        if let Some(create) = GetProcAddress(lib, c"CreateDXGIFactory1".as_ptr().cast()) {
            let create: unsafe extern "system" fn(*const GUID, *mut *mut c_void) -> i32 =
                std::mem::transmute(create);
            let mut factory = std::ptr::null_mut();
            if create(&IID_IDXGI_FACTORY1, &mut factory) >= 0 && !factory.is_null() {
                let enum1: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
                    std::mem::transmute(slot(factory, ENUM_ADAPTERS1));
                let mut i = 0;
                loop {
                    let mut a = std::ptr::null_mut();
                    if enum1(factory, i, &mut a) < 0 || a.is_null() {
                        break;
                    }
                    i += 1;
                    let get: unsafe extern "system" fn(*mut c_void, *mut AdapterDesc1) -> i32 =
                        std::mem::transmute(slot(a, GET_DESC1));
                    let check: unsafe extern "system" fn(
                        *mut c_void,
                        *const GUID,
                        *mut i64,
                    ) -> i32 = std::mem::transmute(slot(a, CHECK_INTERFACE));
                    let mut d: AdapterDesc1 = std::mem::zeroed();
                    let mut v = 0i64;
                    if get(a, &mut d) >= 0 && d.flags & DXGI_ADAPTER_FLAG_SOFTWARE == 0 {
                        let len = d.description.iter().position(|&c| c == 0).unwrap_or(128);
                        let driver = (check(a, &IID_IDXGI_DEVICE, &mut v) >= 0)
                            .then(|| [48, 32, 16, 0].map(|s| (v as u64 >> s) as u16));
                        out.push(GpuAdapter {
                            name: String::from_utf16_lossy(&d.description[..len]),
                            vendor_id: d.vendor_id,
                            luid: gpu_luid(d.luid_high as u32, d.luid_low),
                            vram: d.dedicated_video_memory as u64,
                            driver,
                        });
                    }
                    release(a);
                }
                release(factory);
            }
        }
        FreeLibrary(lib);
    }
    out
}

/// Instance name and value of each wildcard counter path, from one sample.
fn counters(paths: &[&str]) -> Vec<Vec<(String, i64)>> {
    let mut out = vec![Vec::new(); paths.len()];
    // SAFETY: PDH query with buffers sized by PDH; the query is closed.
    unsafe {
        let mut q = std::ptr::null_mut();
        if PdhOpenQueryW(std::ptr::null(), 0, &mut q) != 0 {
            return out;
        }
        let handles: Vec<_> = paths
            .iter()
            .map(|p| {
                let mut c = std::ptr::null_mut();
                (PdhAddEnglishCounterW(q, wide(p).as_ptr(), 0, &mut c) == 0).then_some(c)
            })
            .collect();
        if PdhCollectQueryData(q) == 0 {
            for (slot, c) in out.iter_mut().zip(&handles) {
                let Some(c) = *c else { continue };
                let (mut size, mut count) = (0u32, 0u32);
                let r = PdhGetFormattedCounterArrayW(
                    c,
                    PDH_FMT_LARGE,
                    &mut size,
                    &mut count,
                    std::ptr::null_mut(),
                );
                if r != PDH_MORE_DATA {
                    continue;
                }
                // u64 for the alignment of the items.
                let mut buf = vec![0u64; size as usize / 8 + 1];
                let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
                if PdhGetFormattedCounterArrayW(c, PDH_FMT_LARGE, &mut size, &mut count, items) != 0
                {
                    continue;
                }
                for it in std::slice::from_raw_parts(items, count as usize) {
                    // PDH_CSTATUS_VALID_DATA or PDH_CSTATUS_NEW_DATA
                    if it.FmtValue.CStatus > 1 || it.szName.is_null() {
                        continue;
                    }
                    let len = (0..).take_while(|&i| *it.szName.add(i) != 0).count();
                    let name = String::from_utf16_lossy(std::slice::from_raw_parts(it.szName, len));
                    slot.push((name, it.FmtValue.Anonymous.largeValue));
                }
            }
        }
        PdhCloseQuery(q);
    }
    out
}

/// One reading. The first call in a process takes about 0.5 s (the
/// performance counter library loads), later ones about 15 ms (measured
/// 2026-11-23, 530 processes).
pub fn system_stats() -> SystemStats {
    let t = Instant::now();
    let all = processes();
    let pairs: Vec<(u32, u32)> = all.iter().map(|(p, pp, _)| (*p, *pp)).collect();
    let ours = descendants(std::process::id(), &pairs);
    let gpu = gpu_adapters().into_iter().max_by_key(|a| a.vram);
    let tag = gpu.as_ref().map(|g| g.luid.clone());
    let on_gpu = |instance: &str| {
        tag.as_ref()
            .is_none_or(|t| instance.to_ascii_lowercase().contains(t))
    };
    let mut c = counters(&[
        r"\GPU Adapter Memory(*)\Dedicated Usage",
        r"\GPU Process Memory(*)\Dedicated Usage",
    ]);
    let per_process = c.pop().unwrap_or_default();
    let adapter = c.pop().unwrap_or_default();
    let vram_used = adapter
        .iter()
        .filter(|(i, _)| on_gpu(i))
        .map(|(_, v)| *v)
        .max();
    let processes: Vec<ProcessStats> = ours
        .iter()
        .map(|&pid| {
            let vram: i64 = per_process
                .iter()
                .filter(|(i, _)| pdh_pid(i) == Some(pid) && on_gpu(i))
                .map(|(_, v)| *v)
                .sum();
            ProcessStats {
                pid,
                name: all
                    .iter()
                    .find(|(p, ..)| *p == pid)
                    .map(|(.., n)| n.clone())
                    .unwrap_or_default(),
                ram_mb: private_working_set(pid).map(|b| (b as f64 / MB * 10.0).round() / 10.0),
                vram_mb: (vram as f64 / MB).round() as u64,
            }
        })
        .collect();
    let ram: Vec<f64> = processes.iter().filter_map(|p| p.ram_mb).collect();
    SystemStats {
        gpu: gpu.as_ref().map(|g| g.name.clone()),
        vram_total_mb: gpu.as_ref().map(|g| (g.vram as f64 / MB).round() as u64),
        vram_used_mb: vram_used.map(|v| (v as f64 / MB).round() as u64),
        vram_app_mb: processes.iter().map(|p| p.vram_mb).sum(),
        ram_app_mb: (!ram.is_empty()).then(|| (ram.iter().sum::<f64>() * 10.0).round() / 10.0),
        processes,
        ms: t.elapsed().as_millis() as u64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, LoadLibraryW};

    fn path_of(lib: *mut c_void) -> String {
        let mut buf = [0u16; 520];
        let n = unsafe { GetModuleFileNameW(lib, buf.as_mut_ptr(), buf.len() as u32) };
        String::from_utf16_lossy(&buf[..n as usize]).to_lowercase()
    }

    /// A decoy named like a system library sits next to the test program: a
    /// bare-name load takes it (control), `system_library` does not.
    #[test]
    fn a_library_comes_from_system32_not_from_the_program_folder() {
        let sys = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        let here = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let decoys = [here.join("sensapi.dll"), here.join("mscms.dll")];
        for d in &decoys {
            std::fs::copy(sys.join("version.dll"), d).unwrap();
        }
        let (bare, safe) = unsafe {
            (
                LoadLibraryW(wide("sensapi.dll").as_ptr()),
                system_library("mscms.dll"),
            )
        };
        let (bare_path, safe_path) = (path_of(bare), path_of(safe));
        unsafe {
            FreeLibrary(bare);
            FreeLibrary(safe);
        }
        for d in &decoys {
            let _ = std::fs::remove_file(d);
        }
        assert!(
            bare_path.starts_with(&here.display().to_string().to_lowercase()),
            "control: a bare name loads the planted copy ({bare_path})"
        );
        assert!(
            safe_path.starts_with(&sys.display().to_string().to_lowercase()),
            "{safe_path}"
        );
    }
}
