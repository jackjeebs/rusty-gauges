use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use sysinfo::{Disks, Networks, System};
#[cfg(not(windows))]
use sysinfo::ProcessesToUpdate;

#[cfg(windows)]
use crate::diskio::DiskIo;

#[derive(Clone)]
pub struct CpuInfo {
    pub pct: f32,
    pub freq_mhz: f32,
    pub cores: usize,
    pub model: String,
    pub temp_c: Option<f32>,
}

#[derive(Clone)]
pub struct RamInfo {
    pub pct: f32,
    pub used_gb: f64,
    pub total_gb: f64,
}

#[derive(Clone)]
pub struct DiskInfo {
    pub name: String,
    pub mount: String,
    pub pct: f32,
    pub used_gb: f64,
    pub total_gb: f64,
    pub read_bps: f64,
    pub write_bps: f64,
}

#[derive(Clone)]
pub struct NetInfo {
    pub name: String,
    pub up_bps: f64,
    pub down_bps: f64,
}

#[derive(Clone)]
pub struct BatteryInfo {
    pub pct: f32,
    pub charging: bool,
}

#[derive(Clone)]
pub struct Snapshot {
    pub cpu: CpuInfo,
    pub ram: RamInfo,
    pub disks: Vec<DiskInfo>,
    pub nets: Vec<NetInfo>,
    pub battery: Option<BatteryInfo>,
    pub uptime_secs: u64,
    pub process_count: usize,
}

pub fn empty_snapshot() -> Snapshot {
    Snapshot {
        cpu: CpuInfo { pct: 0.0, freq_mhz: 0.0, cores: 0, model: String::new(), temp_c: None },
        ram: RamInfo { pct: 0.0, used_gb: 0.0, total_gb: 0.0 },
        disks: Vec::new(),
        nets: Vec::new(),
        battery: None,
        uptime_secs: 0,
        process_count: 0,
    }
}

fn disk_to_info(
    disk: &sysinfo::Disk,
    io_map: Option<&HashMap<char, (f64, f64)>>,
) -> DiskInfo {
    let total = disk.total_space() as f64;
    let available = disk.available_space() as f64;
    let used = if total > available { total - available } else { 0.0 };
    let total_gb = bytes_to_gb(total);
    let used_gb = bytes_to_gb(used);
    let pct = if total > 0.0 { used / total * 100.0 } else { 0.0 };
    let mount = disk.mount_point().to_string_lossy().into_owned();
    let letter = mount.chars().next().unwrap_or(' ').to_ascii_uppercase();
    let (read_bps, write_bps) = io_map
        .and_then(|m| m.get(&letter).copied())
        .unwrap_or((0.0, 0.0));
    DiskInfo {
        name: disk.name().to_string_lossy().into_owned(),
        mount,
        pct: pct as f32,
        used_gb,
        total_gb,
        read_bps,
        write_bps,
    }
}

type NetCounter = (u64, u64); // (total_received, total_transmitted)

pub struct Monitor {
    sys: System,
    cpu_model: String,
    disks_cache: Vec<DiskInfo>,
    disks: Disks,
    networks: Networks,
    prev_net: HashMap<String, NetCounter>,
    prev_instant: Instant,
    last_temp: Instant,
    last_enum: Instant,
    cached_temp: Option<f32>,
    cached_process_count: usize,
    #[cfg(windows)]
    disk_io: Option<DiskIo>,
    #[cfg(windows)]
    last_disk_io_retry: Instant,
}

/// An `Instant` 24h in the past (or now if that predates the system clock
/// epoch), so elapsed-based gates fire on first use.
pub(crate) fn stale_instant() -> Instant {
    Instant::now()
        .checked_sub(Duration::from_secs(86_400))
        .unwrap_or_else(Instant::now)
}

impl Monitor {
    pub fn new() -> Self {
        let mut sys = System::new_all();
        // Prime CPU usage once: sysinfo computes usage from a diff, so the first
        // sample is inaccurate / zero; the real value lands on the next refresh.
        sys.refresh_cpu_usage();
        let disks = Disks::new_with_refreshed_list();
        let networks = Networks::new_with_refreshed_list();
        let prev_net: HashMap<String, NetCounter> = networks
            .iter()
            .map(|(name, data)| {
                (name.clone(), (data.total_received(), data.total_transmitted()))
            })
            .collect();
        let cpu_model = sys
            .cpus()
            .first()
            .map(|c| c.brand().to_string())
            .unwrap_or_default();
        let stale = stale_instant();
        Self {
            sys,
            cpu_model,
            disks_cache: Vec::new(),
            disks,
            networks,
            prev_net,
            prev_instant: Instant::now(),
            last_temp: stale,
            last_enum: stale,
            cached_temp: None,
            cached_process_count: 0,
            #[cfg(windows)]
            disk_io: DiskIo::new(),
            #[cfg(windows)]
            last_disk_io_retry: Instant::now(),
        }
    }

    pub fn refresh(&mut self) -> Snapshot {
        let now = Instant::now();
        let elapsed = now.duration_since(self.prev_instant).as_secs_f64();
        self.prev_instant = now;

        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let enum_due = self.last_enum.elapsed() >= Duration::from_secs(30);
        if enum_due {
            self.disks.refresh_list();
        } else {
            self.disks.refresh();
        }
        if enum_due {
            self.networks.refresh_list();
            self.networks.refresh();
        } else {
            self.networks.refresh();
        }
        if enum_due {
            self.last_enum = Instant::now();
        }

        // ---- CPU ----
        let cpus = self.sys.cpus();
        let cores = cpus.len();
        let freq_mhz = cpus.first().map(|c| c.frequency() as f32).unwrap_or(0.0);
        let pct = self.sys.global_cpu_usage();
        if self.last_temp.elapsed() >= Duration::from_secs(1) {
            self.last_temp = Instant::now();
            self.cached_temp = crate::cputemp::read_cpu_temp();
        }
        let temp_c = self.cached_temp;

        // ---- RAM ----
        let total_bytes = self.sys.total_memory() as f64;
        let used_bytes = self.sys.used_memory() as f64;
        let total_gb = bytes_to_gb(total_bytes);
        let used_gb = bytes_to_gb(used_bytes);
        let ram_pct = if total_bytes > 0.0 {
            used_bytes / total_bytes * 100.0
        } else {
            0.0
        };

        // ---- Disks ----
        #[cfg(windows)]
        if self.disk_io.is_none() && self.last_disk_io_retry.elapsed() >= Duration::from_secs(60) {
            self.last_disk_io_retry = Instant::now();
            self.disk_io = DiskIo::new();
        }
        #[cfg(windows)]
        let io = self
            .disk_io
            .as_ref()
            .map(|d| d.sample())
            .unwrap_or_default();
        #[cfg(windows)]
        let io_map: HashMap<char, (f64, f64)> = io
            .iter()
            .filter_map(|(name, read, write)| {
                let letter = name.chars().next()?.to_ascii_uppercase();
                Some((letter, (*read, *write)))
            })
            .collect();
        #[cfg(windows)]
        let io_map_ref: Option<&HashMap<char, (f64, f64)>> = Some(&io_map);
        #[cfg(not(windows))]
        let io_map_ref: Option<&HashMap<char, (f64, f64)>> = None;
        if enum_due {
            let mut disks = Vec::new();
            for disk in &self.disks {
                disks.push(disk_to_info(disk, io_map_ref));
            }
            self.disks_cache = disks;
        } else {
            let mut seen_mounts: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            for disk in &self.disks {
                let info = disk_to_info(disk, io_map_ref);
                seen_mounts.insert(info.mount.clone());
                if let Some(cached) = self
                    .disks_cache
                    .iter_mut()
                    .find(|d| d.mount == info.mount)
                {
                    cached.pct = info.pct;
                    cached.used_gb = info.used_gb;
                    cached.total_gb = info.total_gb;
                    cached.read_bps = info.read_bps;
                    cached.write_bps = info.write_bps;
                } else {
                    self.disks_cache.push(info);
                }
            }
            // Drop mounts vanished since the last enumeration instead
            // of freezing them for up to the next 30 s refresh_list.
            self.disks_cache.retain(|d| seen_mounts.contains(&d.mount));
        }

        // ---- Networks ----
        let mut nets = Vec::new();
        let mut present: Vec<String> = Vec::new();
        for (name, data) in &self.networks {
            if name.contains("Loopback") {
                continue;
            }
            let received = data.total_received();
            let transmitted = data.total_transmitted();
            let (up_bps, down_bps) = self
                .prev_net
                .get(name)
                .map(|&(prev_recv, prev_trans)| {
                    if elapsed > 0.0 {
                        (
                            transmitted.saturating_sub(prev_trans) as f64 / elapsed,
                            received.saturating_sub(prev_recv) as f64 / elapsed,
                        )
                    } else {
                        (0.0, 0.0)
                    }
                })
                .unwrap_or((0.0, 0.0));
            self.prev_net.insert(name.clone(), (received, transmitted));
            present.push(name.clone());
            nets.push(NetInfo {
                name: name.clone(),
                up_bps,
                down_bps,
            });
        }
        let present_set: std::collections::HashSet<&String> = present.iter().collect();
        self.prev_net.retain(|k, _| present_set.contains(k));

        let process_count: usize;
        #[cfg(windows)]
        {
            let mut buf = [0u32; 1024];
            let mut needed: u32 = 0;
            let first = unsafe {
                windows::Win32::System::ProcessStatus::EnumProcesses(
                    buf.as_mut_ptr(),
                    (buf.len() * 4) as u32,
                    &mut needed,
                )
            };
            let capacity = (buf.len() * 4) as u32;
            process_count = if needed > capacity && needed > 0 {
                // Buffer too small: `needed` is the required byte count.
                // Retry once with a Vec sized to it, regardless of whether
                // the first call signalled short buffer via Ok or Err.
                let mut big = vec![0u32; (needed / 4) as usize];
                let mut needed2: u32 = 0;
                let second = unsafe {
                    windows::Win32::System::ProcessStatus::EnumProcesses(
                        big.as_mut_ptr(),
                        (big.len() * 4) as u32,
                        &mut needed2,
                    )
                };
                if matches!(second, Ok(())) && needed2 > 0 {
                    let c = (needed2 / 4) as usize;
                    self.cached_process_count = c;
                    c
                } else {
                    self.cached_process_count
                }
            } else if matches!(first, Ok(())) && needed > 0 {
                let c = (needed / 4) as usize;
                self.cached_process_count = c;
                c
            } else {
                self.cached_process_count
            };
        }
        #[cfg(not(windows))]
        {
            self.sys.refresh_processes(ProcessesToUpdate::All, true);
            self.cached_process_count = self.sys.processes().len();
            process_count = self.cached_process_count;
        }

        let battery = read_battery();
        let uptime_secs = System::uptime();

        Snapshot {
            cpu: CpuInfo {
                pct,
                freq_mhz,
                cores,
                model: self.cpu_model.clone(),
                temp_c,
            },
            ram: RamInfo {
                pct: ram_pct as f32,
                used_gb,
                total_gb,
            },
            disks: self.disks_cache.clone(),
            nets,
            battery,
            uptime_secs,
            process_count,
        }
    }
}

#[derive(Clone)]
pub struct History {
    data: HashMap<String, VecDeque<f32>>,
    max: usize,
}

impl History {
    pub fn new(max_points: usize) -> Self {
        Self {
            data: HashMap::new(),
            max: max_points.max(1),
        }
    }

    pub fn push(&mut self, id: &str, value: f32) {
        let entry = self.data.entry(id.to_string()).or_default();
        entry.push_back(value);
        while entry.len() > self.max {
            entry.pop_front();
        }
    }

    pub fn get(&self, id: &str) -> &VecDeque<f32> {
        static EMPTY: OnceLock<VecDeque<f32>> = OnceLock::new();
        self.data
            .get(id)
            .unwrap_or_else(|| EMPTY.get_or_init(VecDeque::new))
    }
}

pub fn bytes_to_gb(bytes: f64) -> f64 {
    bytes / (1024.0 * 1024.0 * 1024.0)
}

#[cfg(windows)]
fn read_battery() -> Option<BatteryInfo> {
    use windows::Win32::System::Power::{
        GetSystemPowerStatus, SYSTEM_POWER_STATUS,
    };
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe {
        if GetSystemPowerStatus(&mut status).is_err() {
            return None;
        }
    }
    if status.BatteryFlag & 0x80 != 0 {
        return None;
    }
    let percent = (status.BatteryLifePercent <= 100).then_some(status.BatteryLifePercent as f32)?;
    let charging = status.ACLineStatus == 1 || status.BatteryFlag & 0x02 != 0;
    Some(BatteryInfo { pct: percent, charging })
}

#[cfg(not(windows))]
fn read_battery() -> Option<BatteryInfo> {
    None
}

pub fn format_bps(bps: f64) -> String {
    let bps = bps.abs();
    if bps < 1024.0 {
        return format!("{:.0} B/s", bps);
    }
    let kb = bps / 1024.0;
    if kb < 1024.0 {
        return format!("{:.1} KB/s", kb);
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format!("{:.1} MB/s", mb);
    }
    let gb = mb / 1024.0;
    format!("{:.1} GB/s", gb)
}

pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{}d {}h", days, hours)
    } else if hours > 0 {
        format!("{}h {}m", hours, mins)
    } else {
        format!("{}m", mins)
    }
}
