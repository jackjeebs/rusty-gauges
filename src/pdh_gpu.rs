//! AMD/Intel GPU monitoring via DXGI identity and PDH live counters.
//!
//! PDH counters `\GPU Adapter Memory(*)\Dedicated Usage` and
//! `\GPU Engine(*)\Utilization Percentage` give per-adapter live values
//! keyed by LUID. DXGI gives LUID, vendor id, description, and
//! DedicatedVideoMemory. NVIDIA adapters are skipped (NVML covers them).
//! Temperature/power/fan are not exposed by these counters.
//! Non-Windows targets provide a stub. All failures return empty; never panics.

use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct PdhGpuInfo {
    pub name: String,
    pub kind: String,
    pub pct: f32,
    pub vram_pct: Option<f32>,
    pub vram_used_gb: Option<f64>,
    pub vram_total_gb: f64,
    pub is_amd: bool,
}

#[cfg(windows)]
struct Adapter {
    key: LuidKey,
    name: String,
    kind: &'static str,
    total_gb: f64,
    is_amd: bool,
}

pub struct PdhGpu {
    #[cfg(windows)]
    query: crate::pdh::PdhQuery,
    #[cfg(windows)]
    adapters: Vec<Adapter>,
    #[cfg(windows)]
    last_scan: Option<std::time::Instant>,
    #[cfg(windows)]
    used_by_luid: HashMap<(i32, i16), f64>,
    #[cfg(windows)]
    overall_max: HashMap<(i32, i16), f32>,
}

#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, IDXGIFactory1};
#[cfg(windows)]
use windows::Win32::System::Performance::PdhCollectQueryData;

#[cfg(windows)]
impl PdhGpu {
    pub fn new() -> Option<Self> {
        let query = unsafe {
            crate::pdh::open_query(&[
                r"\GPU Adapter Memory(*)\Dedicated Usage",
                r"\GPU Engine(*)\Utilization Percentage",
            ])
        }?;
        Some(Self {
            query,
            adapters: Vec::new(),
            last_scan: None,
            used_by_luid: HashMap::new(),
            overall_max: HashMap::new(),
        })
    }

    pub fn sample(&mut self) -> Vec<PdhGpuInfo> {
        if unsafe { PdhCollectQueryData(self.query.query()) } != 0 {
            return Vec::new();
        }
        if self
            .last_scan
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(60))
        {
            if let Some(adapters) = unsafe { scan_adapters() } {
                self.adapters = adapters;
                self.last_scan = Some(std::time::Instant::now());
            } else {
                // Throttle retries to 60 s.
                self.last_scan = Some(std::time::Instant::now());
            }
        }
        if self.adapters.is_empty() {
            return Vec::new();
        }
        let Some(dedicated_handle) = self.query.handle(0) else {
            return Vec::new();
        };
        let Some(engine_handle) = self.query.handle(1) else {
            return Vec::new();
        };
        let dedicated_rows = unsafe { crate::pdh::fetch_counter_luid(dedicated_handle) };
        let engine_rows = unsafe { crate::pdh::fetch_counter_luid(engine_handle) };

        self.used_by_luid.clear();
        for (key, value, _is_3d) in &dedicated_rows {
            self.used_by_luid.insert(*key, crate::metrics::bytes_to_gb(*value));
        }

        self.overall_max.clear();
        for (key, value, is_3d) in &engine_rows {
            if !is_3d {
                continue;
            }
            let v = *value as f32;
            let entry = self.overall_max.entry(*key).or_insert(0.0);
            if v > *entry {
                *entry = v;
            }
        }

        self.adapters
            .iter()
            .map(|adapter| {
                let pct = self.overall_max.get(&adapter.key).copied().unwrap_or(0.0).clamp(0.0, 100.0);
                let (vram_used_gb, vram_pct) = match self.used_by_luid.get(&adapter.key) {
                    Some(bytes_gb) if adapter.total_gb > 0.0 => (
                        Some(*bytes_gb),
                        Some((bytes_gb / adapter.total_gb * 100.0).clamp(0.0, 100.0) as f32),
                    ),
                    _ => (None, None),
                };
                PdhGpuInfo {
                    name: adapter.name.clone(),
                    kind: adapter.kind.to_string(),
                    pct,
                    vram_pct,
                    vram_used_gb,
                    vram_total_gb: adapter.total_gb,
                    is_amd: adapter.is_amd,
                }
            })
            .collect()
    }
}

#[cfg(windows)]
type LuidKey = (i32, i16);

#[cfg(windows)]
unsafe fn scan_adapters() -> Option<Vec<Adapter>> {
    let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
        return None;
    };
    let mut out = Vec::new();
    for i in 0..256u32 {
        let adapter = match factory.EnumAdapters1(i) {
            Ok(adapter) => adapter,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            // Other errors: return None so the caller keeps previous adapters
            // instead of clearing them with a partial/empty scan.
            Err(_) => return None,
        };
        let Ok(desc) = adapter.GetDesc1() else {
            return None;
        };
        let is_amd = desc.VendorId == 0x1002;
        let kind = match desc.VendorId {
            0x1002 => "AMD GPU",
            0x8086 => "Intel GPU",
            _ => continue,
        };
        let name = String::from_utf16_lossy(&desc.Description)
            .trim_end_matches(|c: char| c == '\0' || c.is_whitespace())
            .to_string();
        let total_gb = crate::metrics::bytes_to_gb(desc.DedicatedVideoMemory as f64);
        let key = (
            desc.AdapterLuid.LowPart as i32,
            desc.AdapterLuid.HighPart as i16,
        );
        out.push(Adapter {
            key,
            name,
            kind,
            total_gb,
            is_amd,
        });
    }
    Some(out)
}

#[cfg(not(windows))]
impl PdhGpu {
    pub fn new() -> Option<Self> {
        None
    }

    pub fn sample(&mut self) -> Vec<PdhGpuInfo> {
        Vec::new()
    }
}
