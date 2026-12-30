//! CPU temperature readers.
//!
//! Tries (a) LibreHardwareMonitor WMI, (b) shared-memory readers for Core Temp /
//! HWiNFO / MSI Afterburner, (c) Intel WMI thermal zones
//! (`root\\Intel` `ThermalZoneInformation` / `Intel_ThermalZone`), (d) ACPI
//! `MSAcpi_ThermalZoneTemperature` WMI, (e) `Win32_PerfFormattedData_Counters_ThermalZoneInformation`.
//! Each source is guarded by a per-source 60s failure latch so one dead WMI
//! namespace does not hammer every poll. All failures return `None`;
//! never panics.
//!
//! Shared-memory parsers adapted from ferloom/Wireless-Device-Battery-Monitor cputemp.rs.

use std::collections::HashMap;
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn read_cpu_temp() -> Option<f32> {
    #[cfg(windows)]
    return windows_impl();
    #[cfg(not(windows))]
    return None;
}

/// Per-source retry gate: once a source fails it is skipped for 60s.
static NEXT_TRY: OnceLock<Mutex<HashMap<&'static str, i64>>> = OnceLock::new();

fn next_try() -> &'static Mutex<HashMap<&'static str, i64>> {
    NEXT_TRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Last-good result cache: `(value, now_secs)` of the most recent success.
static LAST_GOOD: OnceLock<Mutex<Option<(f32, i64)>>> = OnceLock::new();

fn last_good() -> &'static Mutex<Option<(f32, i64)>> {
    LAST_GOOD.get_or_init(|| Mutex::new(None))
}

fn store_last_good(value: f32) {
    if let Ok(mut guard) = last_good().lock() {
        *guard = Some((value, now_secs()));
    }
}

fn cached_last_good() -> Option<f32> {
    let now = now_secs();
    last_good()
        .lock()
        .ok()
        .and_then(|guard| match *guard {
            Some((value, at)) if now.saturating_sub(at) < 10 => Some(value),
            _ => None,
        })
}

fn set_latch(name: &'static str, until: i64) {
    if let Ok(mut gate) = next_try().lock() {
        gate.insert(name, until);
    }
}

/// Invoke one source, honoring its latch. On `Some` the latch is set to
/// `now + 5` (success cooldown); on `None` the source is barred until
/// `now + 60s`.
fn try_source(name: &'static str, f: impl FnOnce() -> Option<f32>) -> Option<f32> {
    let now = now_secs();
    let barred = next_try()
        .lock()
        .ok()
        .is_some_and(|gate| gate.get(name).is_some_and(|t| now < *t));
    if barred {
        return None;
    }
    match f() {
        Some(value) => {
            set_latch(name, now + 5);
            Some(value)
        }
        None => {
            set_latch(name, now + 60);
            None
        }
    }
}

#[cfg(windows)]
fn windows_impl() -> Option<f32> {
    let result = try_source("lhm_wmi", lhm_wmi)
        .or_else(|| try_source("shared_memory", shared_memory))
        .or_else(|| try_source("intel_wmi", intel_wmi))
        .or_else(|| try_source("acpi_wmi", acpi_wmi))
        .or_else(|| try_source("thermal_zone_info", thermal_zone_info));
    if let Some(value) = result {
        store_last_good(value);
        return Some(value);
    }
    cached_last_good()
}

// ---- Variant helpers (Windows only) ----

#[cfg(windows)]
fn variant_f64(v: &wmi::Variant) -> Option<f64> {
    match v {
        wmi::Variant::R8(v) => Some(*v),
        wmi::Variant::R4(v) => Some(*v as f64),
        wmi::Variant::I4(v) => Some(*v as f64),
        wmi::Variant::I8(v) => Some(*v as f64),
        wmi::Variant::UI4(v) => Some(*v as f64),
        wmi::Variant::UI8(v) => Some(*v as f64),
        wmi::Variant::I2(v) => Some(*v as f64),
        wmi::Variant::UI2(v) => Some(*v as f64),
        // Bool is not a numeric reading: true would map to 1.0, inside
        // the temperature acceptance ranges.
        _ => None,
    }
}

#[cfg(windows)]
fn variant_str(v: &wmi::Variant) -> Option<String> {
    match v {
        wmi::Variant::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// now() as i64 seconds since UNIX_EPOCH.
fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---- (a) LibreHardwareMonitor WMI ----

#[cfg(windows)]
fn lhm_wmi() -> Option<f32> {
    let ns = wmi::WMIConnection::with_namespace_path("root\\LibreHardwareMonitor").ok()?;
    let rows: Vec<HashMap<String, wmi::Variant>> = ns
        .raw_query("SELECT Name, Value, SensorType, Identifier, Parent FROM Sensor WHERE SensorType = 'Temperature'")
        .ok()?;

    let mut cpu_rows: Vec<(String, f64)> = Vec::new();
    for row in &rows {
        let parent = row.get("Parent").and_then(variant_str).unwrap_or_default();
        if !parent.to_ascii_lowercase().contains("cpu") {
            continue;
        }
        let name = row.get("Name").and_then(variant_str).unwrap_or_default();
        let value = row.get("Value").and_then(variant_f64).unwrap_or(0.0);
        cpu_rows.push((name, value));
    }

    if cpu_rows.is_empty() {
        return None;
    }

    const PREFERRED: [&str; 6] = [
        "CPU Package",
        "Core (Tctl/Tdie)",
        "CPU (Tctl/Tdie)",
        "Tctl",
        "Package",
        "CPU Core",
    ];
    for preferred in PREFERRED {
        for (name, value) in &cpu_rows {
            if name == preferred && (1.0..=125.0).contains(value) {
                return Some(*value as f32);
            }
        }
    }

    let best = cpu_rows
        .iter()
        .map(|(_, v)| *v)
        .filter(|v| (1.0..=125.0).contains(v))
        .fold(f64::NEG_INFINITY, f64::max);
    if best != f64::NEG_INFINITY {
        return Some(best as f32);
    }
    None
}

// ---- (c) Intel WMI ----

#[cfg(windows)]
fn intel_wmi() -> Option<f32> {
    let ns = wmi::WMIConnection::with_namespace_path("root\\Intel").ok()?;
    let queries = [
        "SELECT CurrentTemperature, Temperature FROM ThermalZoneInformation",
        "SELECT CurrentTemperature, Temperature FROM Intel_ThermalZone",
    ];
    for query in queries {
        let Ok(rows): Result<Vec<HashMap<String, wmi::Variant>>, _> =
            ns.raw_query(query)
        else {
            continue;
        };
        for row in &rows {
            // Try each field in turn: a present-but-invalid
            // CurrentTemperature (e.g. 0) must not block a valid Temperature.
            for field in ["CurrentTemperature", "Temperature"] {
                let Some(v) = row.get(field).and_then(variant_f64) else {
                    continue;
                };
                let c = if v > 200.0 { v / 10.0 - 273.15 } else { v };
                if (1.0..=125.0).contains(&c) {
                    return Some(c as f32);
                }
            }
        }
    }
    None
}

// ---- (d) ACPI WMI ----

#[cfg(windows)]
fn acpi_wmi() -> Option<f32> {
    let ns = wmi::WMIConnection::with_namespace_path("root\\WMI").ok()?;
    let rows: Vec<HashMap<String, wmi::Variant>> =
        ns.raw_query("SELECT CurrentTemperature FROM MSAcpi_ThermalZoneTemperature")
            .ok()?;
    for row in &rows {
        let v = row.get("CurrentTemperature").and_then(variant_f64).unwrap_or(0.0);
        let c = v / 10.0 - 273.15;
        if (31.0..=120.0).contains(&c) {
            return Some(c as f32);
        }
    }
    None
}

// ---- (e) Thermal zone performance counters ----

#[cfg(windows)]
fn thermal_zone_info() -> Option<f32> {
    let ns = wmi::WMIConnection::with_namespace_path("root\\cimv2").ok()?;
    let Ok(rows): Result<Vec<HashMap<String, wmi::Variant>>, _> = ns.raw_query(
        "SELECT Temperature, HighPrecisionTemperature FROM Win32_PerfFormattedData_Counters_ThermalZoneInformation",
    ) else {
        return None;
    };
    let mut best: Option<f64> = None;
    for row in &rows {
        let hp = row
            .get("HighPrecisionTemperature")
            .and_then(variant_f64)
            .map(|v| v / 10.0 - 273.15)
            .filter(|c| (31.0..=120.0).contains(c));
        let c = hp.or_else(|| {
            row.get("Temperature")
                .and_then(variant_f64)
                .map(|v| v - 273.15)
                .filter(|c| (31.0..=120.0).contains(c))
        });
        if let Some(c) = c {
            best = Some(best.map_or(c, |b| b.max(c)));
        }
    }
    best.map(|c| c as f32)
}

// ---- (b) Shared memory readers ----

/// Little-endian `u32` read at `off`, bounds-checked against `buf`.
fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    buf.get(off..off + 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
}

/// Fahrenheit-to-Celsius conversion, applied only when `fahrenheit` is true.
fn to_celsius(t: f64, fahrenheit: bool) -> f64 {
    if fahrenheit {
        (t - 32.0) * 5.0 / 9.0
    } else {
        t
    }
}

#[cfg(windows)]
fn shared_memory() -> Option<f32> {
    core_temp().or_else(hwinfo).or_else(afterburner)
}

/// Open a file-mapping object, map a whole view, size it via VirtualQuery (cap
// 8 MiB), and return the copied bytes. Never panics.
#[cfg(windows)]
fn map_whole(name: &[u16]) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MapViewOfFile, MEMORY_BASIC_INFORMATION, OpenFileMappingW, UnmapViewOfFile,
        VirtualQuery,
    };

    let hmap: HANDLE = match unsafe {
        OpenFileMappingW(FILE_MAP_READ.0, false, windows::core::PCWSTR::from_raw(name.as_ptr()))
    } {
        Ok(h) => h,
        Err(_) => return None,
    };
    if hmap.is_invalid() {
        unsafe { let _ = CloseHandle(hmap); }
        return None;
    }
    let view = unsafe { MapViewOfFile(hmap, FILE_MAP_READ, 0, 0, 0) };
    if view.Value.is_null() {
        unsafe { let _ = CloseHandle(hmap); }
        return None;
    }
    let mut mbi = MEMORY_BASIC_INFORMATION::default();
    let region = unsafe {
        VirtualQuery(
            Some(view.Value as *const _),
            &mut mbi,
            std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if region == 0 {
        unsafe {
            let _ = UnmapViewOfFile(view);
            let _ = CloseHandle(hmap);
        }
        return None;
    }
    let size = mbi.RegionSize as usize;
    let size = size.min(8 * 1024 * 1024);
    let mut buf = vec![0u8; size];
    unsafe {
        ptr::copy_nonoverlapping(view.Value as *const u8, buf.as_mut_ptr(), size);
        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(hmap);
    }
    Some(buf)
}

#[cfg(windows)]
fn core_temp() -> Option<f32> {
    let name: Vec<u16> = "CoreTempMappingObjectEx".encode_utf16().chain(std::iter::once(0)).collect();
    let buf = map_whole(&name)?;
    parse_core_temp(&buf)
}

    /// Core Temp shared memory parser (adapted from ferloom).
    pub fn parse_core_temp(buf: &[u8]) -> Option<f32> {
        const TJ_MAX: usize = 1024;
        const CORES: usize = 1536;
        const TEMPS: usize = 1544;
        const FAHRENHEIT: usize = 2684;
        const DELTA: usize = 2685;
        let read_f32 = |off: usize| buf.get(off..off + 4).and_then(|b| b.try_into().ok()).map(f32::from_le_bytes);
        let cores = read_u32_le(buf, CORES)? as usize;
        let cpus = read_u32_le(buf, CORES + 4)? as usize;
        if cores == 0 {
            return None;
        }
        let count = cores.checked_mul(cpus.max(1)).filter(|n| (1..=256).contains(n))?;
        let fahrenheit = buf.get(FAHRENHEIT).copied().unwrap_or(0) != 0;
        let delta = buf.get(DELTA).copied().unwrap_or(0) != 0;
        let mut hottest: Option<f32> = None;
        for i in 0..count {
            let Some(raw) = read_f32(TEMPS + 4 * i) else { break };
            let mut t = f64::from(raw);
            if delta {
                let Some(tj_max) = read_u32_le(buf, TJ_MAX + 4 * (i / cores).min(127)) else { break };
                t = f64::from(tj_max) - t;
            }
            t = to_celsius(t, fahrenheit);
            if (1.0..=125.0).contains(&t) {
                hottest = Some(hottest.map_or(t as f32, |h| h.max(t as f32)));
            }
        }
        hottest
    }

#[cfg(windows)]
fn hwinfo() -> Option<f32> {
    let name: Vec<u16> = "Global\\HWiNFO_SENS_SM2".encode_utf16().chain(std::iter::once(0)).collect();
    let buf = map_whole(&name)?;
    parse_hwinfo(&buf)
}

    /// HWiNFO shared memory parser (adapted from ferloom). Iterates the sensor
    /// record array described by the header (offset/size/count at 32/36/40).
    pub fn parse_hwinfo(buf: &[u8]) -> Option<f32> {
        let read_i64 = |off: usize| buf.get(off..off + 8).and_then(|b| b.try_into().ok()).map(i64::from_le_bytes);
        if read_u32_le(buf, 0)? != 0x5369_5748 {
            return None;
        }
        let now = now_secs();
        let ts = read_i64(12)?;
        if ts > now || now.saturating_sub(ts) > 30 {
            return None;
        }
        let offset = read_u32_le(buf, 32)? as usize;
        let size = read_u32_le(buf, 36)? as usize;
        let count = read_u32_le(buf, 40)? as usize;
        if size < 292 {
            return None;
        }
        const LABELS: [&str; 5] = ["CPU (Tctl/Tdie)", "CPU Package", "CPU Die (average)", "CPU (Tdie)", "CPU"];
        let mut best: Option<(usize, f32)> = None;
        for i in 0..count.min(4096) {
            let Some(from) = offset.checked_add(i * size) else { break };
            let Some(rec) = buf.get(from..from + size) else { break };
            let Some(kind) = rec.get(0..4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes) else { break };
            if kind != 1 {
                continue;
            }
            let label = rec.get(12..140).map(|b| String::from_utf8_lossy(b).trim_end_matches('\0').to_string()).unwrap_or_default();
            let Some(rank) = LABELS.iter().position(|l| *l == label) else { continue };
            let Some(value) = rec.get(284..292).and_then(|b| b.try_into().ok()).map(f64::from_le_bytes) else { break };
            let fahrenheit = rec.get(268..284).map(|b| b.contains(&b'F')).unwrap_or(false);
            let t = to_celsius(value, fahrenheit);
            if (1.0..=125.0).contains(&t) && best.is_none_or(|b| rank < b.0) {
                best = Some((rank, t as f32));
            }
        }
        best.map(|(_, v)| v)
    }

#[cfg(windows)]
fn afterburner() -> Option<f32> {
    let name: Vec<u16> = "MAHMSharedMemory".encode_utf16().chain(std::iter::once(0)).collect();
    let buf = map_whole(&name)?;
    parse_afterburner(&buf)
}

    /// MSI Afterburner shared memory parser (adapted from ferloom). Iterates the
    /// entry array described by the header (header/count/size at 8/12/16).
    pub fn parse_afterburner(buf: &[u8]) -> Option<f32> {
        if read_u32_le(buf, 0)? != 0x4D41_484D {
            return None;
        }
        let now = now_secs();
        let ts = read_u32_le(buf, 20)? as i64;
        if ts > now || now.saturating_sub(ts) > 30 {
            return None;
        }
        let header = read_u32_le(buf, 8)? as usize;
        let count = read_u32_le(buf, 12)? as usize;
        let size = read_u32_le(buf, 16)? as usize;
        if size < 1324 {
            return None;
        }
        for i in 0..count.min(1024) {
            let Some(from) = header.checked_add(i * size) else { break };
            let Some(entry) = buf.get(from..from + size) else { break };
            let Some(source) = entry.get(1320..1324).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes) else { break };
            if source != 0x80 {
                continue;
            }
            let Some(value) = entry.get(1300..1304).and_then(|b| b.try_into().ok()).map(f32::from_le_bytes) else { break };
            // No fixed unit offset is evidenced for this entry layout
            // (value at 1300, source at 1320; HWiNFO's 268..284 unit
            // field is HWiNFO-specific), so check only the final
            // non-NUL byte of the 260..520 string field, not any 'F'.
            let fahrenheit = entry
                .get(260..520)
                .is_some_and(|b| b.iter().rev().find(|&&c| c != 0).copied() == Some(b'F'));
            let t = to_celsius(f64::from(value), fahrenheit);
            if (1.0..=125.0).contains(&t) {
                return Some(t as f32);
            }
        }
        None
    }

// ---- Tests ----

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn core_temp_hottest_core() {
            let mut buf = vec![0u8; 2700];
            buf[1536..1540].copy_from_slice(&2u32.to_le_bytes());
            buf[1540..1544].copy_from_slice(&1u32.to_le_bytes());
            buf[1544..1548].copy_from_slice(&40.0f32.to_le_bytes());
            buf[1548..1552].copy_from_slice(&70.0f32.to_le_bytes());
            assert_eq!(parse_core_temp(&buf), Some(70.0));
        }

        #[test]
        fn core_temp_tjmax_delta_fahrenheit() {
            // Delta mode: value is distance to TjMax (203). 63C delta -> 140C? No:
            // 203 - 63 = 140 is implausible; use TjMax 203, delta 63.0 (stored as f32)
            // -> 140C rejected; second core delta 81.0 -> 122C. Expect 122.
            let mut buf = vec![0u8; 2700];
            buf[1536..1540].copy_from_slice(&2u32.to_le_bytes());
            buf[1540..1544].copy_from_slice(&1u32.to_le_bytes());
            buf[1024..1028].copy_from_slice(&203u32.to_le_bytes());
            buf[1544..1548].copy_from_slice(&63.0f32.to_le_bytes());
            buf[1548..1552].copy_from_slice(&81.0f32.to_le_bytes());
            buf[2685] = 1; // DELTA
            assert_eq!(parse_core_temp(&buf), Some(122.0));
        }

        #[test]
        fn core_temp_fahrenheit() {
            let mut buf = vec![0u8; 2700];
            buf[1536..1540].copy_from_slice(&1u32.to_le_bytes());
            buf[1540..1544].copy_from_slice(&1u32.to_le_bytes());
            buf[1544..1548].copy_from_slice(&158.0f32.to_le_bytes());
            buf[2684] = 1; // FAHRENHEIT
            assert_eq!(parse_core_temp(&buf), Some(70.0));
        }

        #[test]
        fn hwinfo_picks_preferred_label() {
            // Header at 32/36/40: offset 44, record size 460, 3 records.
            let size = 460usize;
            let mut buf = vec![0u8; 44 + 3 * size];
            buf[0..4].copy_from_slice(&0x5369_5748u32.to_le_bytes());
            buf[12..20].copy_from_slice(&now_secs().to_le_bytes());
            buf[32..36].copy_from_slice(&44u32.to_le_bytes());
            buf[36..40].copy_from_slice(&(size as u32).to_le_bytes());
            buf[40..44].copy_from_slice(&3u32.to_le_bytes());
            for (i, (kind, label, value)) in [(1u32, "CPU", 40.0f64), (1u32, "CPU Package", 65.0), (1u32, "CPU (Tctl/Tdie)", 71.5)].into_iter().enumerate() {
                let r = 44 + i * size;
                buf[r..r + 4].copy_from_slice(&kind.to_le_bytes());
                buf[r + 12..r + 12 + label.len()].copy_from_slice(label.as_bytes());
                buf[r + 284..r + 292].copy_from_slice(&value.to_le_bytes());
            }
            assert_eq!(parse_hwinfo(&buf), Some(71.5));
            let mut stale = buf.clone();
            stale[12..20].copy_from_slice(&(now_secs() - 60).to_le_bytes());
            assert_eq!(parse_hwinfo(&stale), None);
        }

        #[test]
        fn afterburner_finds_cpu_source_entry() {
            // Header at 8/12/16: header 32, 2 entries, entry size 1324.
            let size = 1324usize;
            let mut buf = vec![0u8; 32 + 2 * size];
            buf[0..4].copy_from_slice(&0x4D41_484Du32.to_le_bytes());
            buf[8..12].copy_from_slice(&32u32.to_le_bytes());
            buf[12..16].copy_from_slice(&2u32.to_le_bytes());
            buf[16..20].copy_from_slice(&(size as u32).to_le_bytes());
            buf[20..24].copy_from_slice(&(now_secs() as u32).to_le_bytes());
            for (i, (source, value)) in [(0u32, 90.0f32), (0x80, 55.2f32)].into_iter().enumerate() {
                let e = 32 + i * size;
                buf[e + 1300..e + 1304].copy_from_slice(&value.to_le_bytes());
                buf[e + 1320..e + 1324].copy_from_slice(&source.to_le_bytes());
            }
            assert_eq!(parse_afterburner(&buf), Some(55.2));
            let mut stale = buf.clone();
            stale[20..24].copy_from_slice(&((now_secs() - 60) as u32).to_le_bytes());
            assert_eq!(parse_afterburner(&stale), None);
        }
    }
