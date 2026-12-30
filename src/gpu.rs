//! GPU monitoring module for OpenCode.

use nvml_wrapper::enum_wrappers::device::TemperatureSensor;
use std::time::{Duration, Instant};

/// Information about a single GPU device.
#[derive(Clone, Debug)]
pub struct GpuInfo {
    pub index: usize,
    pub name: String,
    pub kind: String,
    pub pct: f32,
    pub temp_c: Option<f32>,
    pub fan_pct: Option<f32>,
    pub power_w: Option<f32>,
    pub fan_rpm: Option<u32>,
    pub vram_pct: Option<f32>,
    pub vram_used_gb: Option<f64>,
    pub vram_total_gb: Option<f64>,
}

impl GpuInfo {
    pub fn has_vram_gauge(&self) -> bool {
        self.vram_pct.is_some() && self.vram_total_gb.is_some_and(|t| t >= 1.0)
    }
}

fn device_name(device: &nvml_wrapper::Device, index: u32) -> String {
    device.name().unwrap_or_else(|_| format!("GPU {}", index))
}

/// Monitor wrapper around Nvml.
pub struct GpuMonitor {
    nvml: Option<nvml_wrapper::Nvml>,
    // Cached static info as `(NVML index, name)`. `nvml_wrapper::Device`
    // is not `Clone` and borrows the `Nvml` instance, so handles cannot
    // be stored alongside it; re-obtain the device by index per poll.
    cached_devices: Vec<(u32, String)>,
    cached_count: Option<u32>,
    last_slow: Instant,
    // Per-NVML-index `(temp_c, fan_pct, power_w)` from the last 1 Hz pass.
    slow_cache: Vec<(Option<f32>, Option<f32>, Option<f32>)>,
    #[cfg(windows)]
    pdh: Option<crate::pdh_gpu::PdhGpu>,
    last_nvml_retry: Instant,
    #[cfg(windows)]
    last_pdh_retry: Instant,
}

impl GpuMonitor {
    /// Create a new monitor instance. Initializes Nvml once.
    pub fn new() -> Self {
        let nvml = nvml_wrapper::Nvml::init();
        #[cfg(windows)]
        let pdh = crate::pdh_gpu::PdhGpu::new();
        Self {
            nvml: if let Ok(nvml) = nvml {
                Some(nvml)
            } else {
                None
            },
            cached_devices: Vec::new(),
            cached_count: None,
            last_slow: crate::metrics::stale_instant(),
            slow_cache: Vec::new(),
            #[cfg(windows)]
            pdh,
            last_nvml_retry: Instant::now(),
            #[cfg(windows)]
            last_pdh_retry: Instant::now(),
        }
    }

    /// Refresh the monitor data. Returns a vector of GpuInfo for each device.
    pub fn refresh(&mut self) -> Vec<GpuInfo> {
        let mut out = Vec::new();
        if self.nvml.is_none() && self.last_nvml_retry.elapsed() >= Duration::from_secs(60) {
            self.last_nvml_retry = Instant::now();
            self.nvml = nvml_wrapper::Nvml::init().ok();
        }
        #[cfg(windows)]
        if self.pdh.is_none() && self.last_pdh_retry.elapsed() >= Duration::from_secs(60) {
            self.last_pdh_retry = Instant::now();
            self.pdh = crate::pdh_gpu::PdhGpu::new();
        }

        if let Some(nvml) = &self.nvml {
            // On Err skip the NVML section entirely, keeping cached state;
            // unwrap_or(0) would rebuild as zero GPUs and clear the cache.
            if let Ok(count) = nvml.device_count() {

            if self.cached_count != Some(count) {
                let mut rebuilt = Vec::with_capacity(count as usize);
                for i in 0..count {
                    if let Ok(device) = nvml.device_by_index(i) {
                        rebuilt.push((i, device_name(&device, i)));
                    }
                }
                self.cached_devices = rebuilt;
                self.cached_count = Some(count);
                self.slow_cache.clear();
            }

            let slow_due = self.last_slow.elapsed() >= Duration::from_secs(1);
            if slow_due {
                self.last_slow = Instant::now();
            }

            for i in 0..count {
                let Ok(device) = nvml.device_by_index(i) else {
                    continue;
                };

                let name = self
                    .cached_devices
                    .iter()
                    .find(|(idx, _)| *idx == i)
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| device_name(&device, i));
                let pct = device
                    .utilization_rates()
                    .map(|u| u.gpu as f32)
                    .unwrap_or(0.0);

                let (temp_c, fan_pct, power_w) = if slow_due {
                    let temp_c = device
                        .temperature(TemperatureSensor::Gpu)
                        .ok()
                        .map(|t| t as f32);
                    let fan_pct = device.fan_speed(0).ok().map(|v| v as f32);
                    let power_w = device.power_usage().ok().map(|mw| mw as f32 / 1000.0);
                    if self.slow_cache.len() <= i as usize {
                        self.slow_cache.resize(i as usize + 1, (None, None, None));
                    }
                    self.slow_cache[i as usize] = (temp_c, fan_pct, power_w);
                    (temp_c, fan_pct, power_w)
                } else {
                    self.slow_cache
                        .get(i as usize)
                        .copied()
                        .unwrap_or((None, None, None))
                };

                let (vram_pct, vram_used_gb, vram_total_gb) = match device.memory_info() {
                    Ok(m) => {
                        let used_gb = crate::metrics::bytes_to_gb(m.used as f64);
                        let total_gb = crate::metrics::bytes_to_gb(m.total as f64);
                        let pct = if m.total > 0 {
                            Some(((used_gb / total_gb) * 100.0).clamp(0.0, 100.0) as f32)
                        } else {
                            None
                        };
                        (pct, Some(used_gb), Some(total_gb))
                    }
                    Err(_) => (None, None, None),
                };

                let kind = "NVIDIA GPU".into();
                out.push(GpuInfo {
                    index: i as usize,
                    name,
                    kind,
                    pct,
                    temp_c,
                    fan_pct,
                    power_w,
                    fan_rpm: None,
                    vram_pct,
                    vram_used_gb,
                    vram_total_gb,
                });
            }
            }
        }

        #[cfg(windows)]
        if let Some(pdh) = &mut self.pdh {
            let mut entries: Vec<crate::pdh_gpu::PdhGpuInfo> = pdh.sample();
            let amd_count = entries.iter().filter(|e| e.is_amd).count();
            let mut adl: Option<crate::adl::AdlReadout> = None;
            if amd_count == 1 {
                if let Some(pos) = entries.iter().position(|e| e.is_amd) {
                    let vram_total_gb = entries[pos].vram_total_gb;
                    adl = crate::adl::sample_for(vram_total_gb);
                    if let Some(r) = adl.as_ref() {
                        if let Some(a) = r.activity_gfx_pct {
                            entries[pos].pct = a.clamp(0.0, 100.0);
                        }
                    }
                }
            }

            for g in entries {
                let (temp_c, power_w, fan_rpm) = if g.is_amd {
                    match &adl {
                        Some(r) => (r.temperature_c, r.power_w, r.fan_rpm),
                        None => (None, None, None),
                    }
                } else {
                    (None, None, None)
                };
                out.push(GpuInfo {
                    index: out.len(),
                    name: g.name,
                    kind: g.kind,
                    pct: g.pct,
                    temp_c,
                    fan_pct: None,
                    power_w,
                    fan_rpm,
                    vram_pct: g.vram_pct,
                    vram_used_gb: g.vram_used_gb,
                    vram_total_gb: Some(g.vram_total_gb),
                });
            }
        }

        out
    }
}
