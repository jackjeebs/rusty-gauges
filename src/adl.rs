//! AMD legacy ADL (ADL2) telemetry via `atiadlxx.dll`.
//!
//! Dependency-free runtime loading: `LoadLibraryExW` + `GetProcAddress`
//! from the `windows` crate, `std` synchronization only
//! (`OnceLock`/`Mutex`), no `once_cell`/`libloading` and no Cargo.toml
//! changes. The DLL and the ADL context are loaded once and kept for the
//! process lifetime, mirroring upstream all-smi (the context is never
//! destroyed).
//!
//! The FFI layout is transcribed from lablup/all-smi
//! (`src/device/readers/amd_adl/ffi.rs`): `ADL_PMLOG_MAX_SENSORS` is 256,
//! `AdlPmLogDataOutput` is a leading `c_int` size word followed by a
//! packed 256-entry `AdlSingleSensorData` array (2052 bytes total), and
//! reads go through a padded buffer (`AdlPmLogDataBuffer`) that adds
//! 3x headroom so an oversized driver write lands inside our allocation.
//! `ADL_OK` is 0.
//!
//! Sensor indices (`ADLSensorType`): CLK_GFXCLK 1, TEMP_EDGE 8, TEMP_MEM
//! 9, FAN_RPM 14, ACTIVITY_GFX 19, ASIC_POWER 23, TEMP_HOTSPOT 27,
//! TEMP_GFX 28, GFX_POWER 30, BOARD_POWER 73.
//!
//! Only ADL2 (legacy ADL) is supported, not ADLX. ADL_OK = 0.

use std::ffi::c_int;
#[cfg(windows)]
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// `ADL_PMLOG_MAX_SENSORS` from `adl_structures.h`.
pub const ADL_PMLOG_MAX_SENSORS: usize = 256;

/// `ADL_OK`, the success status shared by every ADL entry point.
pub const ADL_OK: c_int = 0;

// ---------------------------------------------------------------------------
// PMLog table layout (transcribed from upstream all-smi ffi.rs)

/// One entry of `ADLPMLogDataOutput::sensors`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AdlSingleSensorData {
    pub supported: c_int,
    pub value: c_int,
}

/// `ADLPMLogDataOutput`: a fixed-size, sensor-index-addressed table.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AdlPmLogDataOutput {
    pub ul_size: c_int,
    pub sensors: [AdlSingleSensorData; ADL_PMLOG_MAX_SENSORS],
}

impl Default for AdlPmLogDataOutput {
    fn default() -> Self {
        Self {
            ul_size: 0,
            sensors: [AdlSingleSensorData::default(); ADL_PMLOG_MAX_SENSORS],
        }
    }
}

/// A PMLog output buffer with trailing headroom. `output` sits at the
/// start of the allocation; the pointer handed to ADL is derived from
/// the whole buffer so oversized writes land in the padding.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AdlPmLogDataBuffer {
    pub output: AdlPmLogDataOutput,
    _headroom: [AdlSingleSensorData; ADL_PMLOG_MAX_SENSORS * 3],
}

impl Default for AdlPmLogDataBuffer {
    fn default() -> Self {
        Self {
            output: AdlPmLogDataOutput::default(),
            _headroom: [AdlSingleSensorData::default(); ADL_PMLOG_MAX_SENSORS * 3],
        }
    }
}

impl AdlPmLogDataBuffer {
    /// The filled-in table, or `None` when the driver reported a size
    /// that conflicts with the layout declared here. A zero size is
    /// accepted (drivers leave it unset).
    fn validated(&self) -> Option<&AdlPmLogDataOutput> {
        let reported = self.output.ul_size;
        if reported == 0 || reported as usize == std::mem::size_of::<AdlPmLogDataOutput>() {
            return Some(&self.output);
        }
        None
    }
}

const _: () = assert!(
    std::mem::size_of::<AdlSingleSensorData>() == 8,
    "ADLSingleSensorData must be two 32-bit ints"
);
const _: () = assert!(
    std::mem::align_of::<AdlSingleSensorData>() == 4,
    "ADLSingleSensorData must be 4-byte aligned, or the sensor array strides wrong"
);
const _: () = assert!(
    std::mem::size_of::<AdlPmLogDataOutput>() == 4 + 8 * ADL_PMLOG_MAX_SENSORS,
    "ADLPMLogDataOutput must be a leading int (2052 bytes total) followed by a packed 256-entry sensor array"
);
const _: () = assert!(
    std::mem::size_of::<AdlPmLogDataBuffer>() > std::mem::size_of::<AdlPmLogDataOutput>(),
    "the headroom must actually extend the allocation"
);

/// Sensor indices (`ADLSensorType`) consumed by this reader.
pub const ADL_TEMP_EDGE: usize = 8;
pub const ADL_FAN_RPM: usize = 14;
pub const ADL_ACTIVITY_GFX: usize = 19;
pub const ADL_ASIC_POWER: usize = 23;
pub const ADL_TEMP_HOTSPOT: usize = 27;
pub const ADL_TEMP_GFX: usize = 28;
pub const ADL_GFX_POWER: usize = 30;
pub const ADL_BOARD_POWER: usize = 73;

/// One reduced PMLog readout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AdlReadout {
    pub temperature_c: Option<f32>,
    pub power_w: Option<f32>,
    pub fan_rpm: Option<u32>,
    pub activity_gfx_pct: Option<f32>,
}

/// Pure extraction: only entries with `supported != 0` and an in-range
/// value are used. Returns `None` when nothing was extracted.
///
/// In-range bands: temp -40..=150, power 0..=1000, fan 0..=20000,
/// activity 0..=100. Power preference: BOARD_POWER, then ASIC_POWER,
/// then GFX_POWER. Primary temp: EDGE, then GFX, then HOTSPOT.
#[allow(dead_code)] // only called on Windows; kept shared so tests run everywhere
fn extract(output: &AdlPmLogDataOutput) -> Option<AdlReadout> {
    let sensor = |output: &AdlPmLogDataOutput, index: usize, range: std::ops::RangeInclusive<i32>| -> Option<i32> {
        let entry = output.sensors.get(index)?;
        if entry.supported == 0 {
            return None;
        }
        range.contains(&entry.value).then_some(entry.value)
    };

    let temperature_c = sensor(output, ADL_TEMP_EDGE, -40..=150)
        .or_else(|| sensor(output, ADL_TEMP_GFX, -40..=150))
        .or_else(|| sensor(output, ADL_TEMP_HOTSPOT, -40..=150))
        .map(|v| v as f32);
    let power_w = sensor(output, ADL_BOARD_POWER, 0..=1000)
        .or_else(|| sensor(output, ADL_ASIC_POWER, 0..=1000))
        .or_else(|| sensor(output, ADL_GFX_POWER, 0..=1000))
        .map(|v| v as f32);
    let fan_rpm = sensor(output, ADL_FAN_RPM, 0..=20_000).map(|v| v as u32);
    let activity_gfx_pct = sensor(output, ADL_ACTIVITY_GFX, 0..=100).map(|v| v as f32);

    let readout = AdlReadout {
        temperature_c,
        power_w,
        fan_rpm,
        activity_gfx_pct,
    };
    if readout.temperature_c.is_none()
        && readout.power_w.is_none()
        && readout.fan_rpm.is_none()
        && readout.activity_gfx_pct.is_none()
    {
        None
    } else {
        Some(readout)
    }
}

// ---------------------------------------------------------------------------
// Windows runtime

#[cfg(windows)]
mod win {
    use super::*;

    use windows::Win32::Foundation::{FreeLibrary, HANDLE, HMODULE};
    use windows::core::{PCSTR, PCWSTR};
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    use windows::Win32::System::Memory::{GetProcessHeap, HEAP_FLAGS, HeapAlloc};

    /// `ADL2_Adapter_ASICFamilyType_Get` flags from `adl_defines.h`.
    const ADL_ASIC_DISCRETE: c_int = 1 << 0;
    const ADL_ASIC_INTEGRATED: c_int = 1 << 1;
    const ADL_ASIC_FUSION: c_int = 1 << 5;

    /// Minimum Overdrive generation ranked as a PMLog candidate. Caps only
    /// rank; a successful PMLog read is the only capability test.
    const MIN_OVERDRIVE_VERSION: c_int = 7;

    /// How long to wait before re-scanning after a scan found nothing.
    const RESCAN_INTERVAL: Duration = Duration::from_secs(60);

    /// Full wide path to `atiadlxx.dll` under the system directory.
    fn adl_dll_path() -> Option<Vec<u16>> {
        use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
        let mut dir = [0u16; 260];
        let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) };
        if len == 0 || len as usize > dir.len() {
            return None;
        }
        let mut wide: Vec<u16> = dir[..len as usize].to_vec();
        if !wide.is_empty() && wide[wide.len() - 1] != b'\\' as u16 {
            wide.push(b'\\' as u16);
        }
        wide.extend("atiadlxx.dll".encode_utf16());
        wide.push(0);
        Some(wide)
    }

    type Adl2MainControlCreate = unsafe extern "C" fn(
        callback: unsafe extern "system" fn(c_int) -> *mut std::ffi::c_void,
        enum_connected_adapters: c_int,
        context: *mut *mut std::ffi::c_void,
    ) -> c_int;

    type Adl2AdapterNumberOfAdaptersGet =
        unsafe extern "C" fn(context: *mut std::ffi::c_void, num_adapters: *mut c_int) -> c_int;

    type Adl2OverdriveCaps = unsafe extern "C" fn(
        context: *mut std::ffi::c_void,
        adapter_index: c_int,
        supported: *mut c_int,
        enabled: *mut c_int,
        version: *mut c_int,
    ) -> c_int;

    type Adl2NewQueryPmLogDataGet = unsafe extern "C" fn(
        context: *mut std::ffi::c_void,
        adapter_index: c_int,
        output: *mut AdlPmLogDataOutput,
    ) -> c_int;

    type Adl2AdapterAsicFamilyTypeGet = unsafe extern "C" fn(
        context: *mut std::ffi::c_void,
        adapter_index: c_int,
        asic_types: *mut c_int,
        valids: *mut c_int,
    ) -> c_int;

    /// What `ADL2_Adapter_ASICFamilyType_Get` says an adapter is.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum AdlAsicFamily {
        Integrated,
        Discrete,
        Unknown,
    }

    impl AdlAsicFamily {
        fn from_adl(types: c_int, valids: c_int) -> Self {
            let flags = types & valids;
            if flags & ADL_ASIC_INTEGRATED != 0 {
                Self::Integrated
            } else if flags & ADL_ASIC_DISCRETE != 0 {
                Self::Discrete
            } else if flags & ADL_ASIC_FUSION != 0 {
                Self::Integrated
            } else {
                Self::Unknown
            }
        }
    }

    /// `ADL_MAIN_MALLOC_CALLBACK`: allocate from the process heap, never
    /// from Rust's global allocator. Null on size <= 0.
    unsafe extern "system" fn adl_malloc(size: c_int) -> *mut std::ffi::c_void {
        if size <= 0 {
            return std::ptr::null_mut();
        }
        unsafe {
            let Ok(heap) = GetProcessHeap() else {
                return std::ptr::null_mut();
            };
            HeapAlloc(heap, HEAP_FLAGS::default(), size as usize)
        }
    }

    /// Resolve one exported symbol as function type `T`. `GetProcAddress`
    /// returns `Option<PROC>` in windows 0.58; transmute the opaque proc
    /// through a raw pointer (function pointers share its size).
    fn resolve<T>(module: HMODULE, name: &str) -> Option<T> {
        let buf: Vec<u8> = name.bytes().chain(std::iter::once(0)).collect();
        let proc = unsafe { GetProcAddress(module, PCSTR::from_raw(buf.as_ptr())) }?;
        let addr: usize = unsafe { std::mem::transmute_copy(&proc) };
        if std::mem::size_of::<T>() != std::mem::size_of::<usize>() {
            return None;
        }
        Some(unsafe { std::mem::transmute_copy(&(addr as *mut std::ffi::c_void)) })
    }

    pub(crate) struct AdlRuntime {
        _module: HMODULE,
        context: *mut std::ffi::c_void,
        number_of_adapters: Adl2AdapterNumberOfAdaptersGet,
        overdrive_caps: Adl2OverdriveCaps,
        query_pmlog: Adl2NewQueryPmLogDataGet,
        asic_family_type_get: Option<Adl2AdapterAsicFamilyTypeGet>,
        confirmed_index: Option<c_int>,
        confirmed_family: Option<AdlAsicFamily>,
        chosen_index: Option<c_int>,
        last_scan: Option<Instant>,
    }

    // The DLL handle and context are opaque pointers only touched under the
    // process-wide mutex, so the runtime is safe to move between threads.
    unsafe impl Send for AdlRuntime {}

    impl AdlRuntime {
        fn open_with_module(module: HMODULE) -> Option<Self> {
            let create: Adl2MainControlCreate = resolve(module, "ADL2_Main_Control_Create")?;
            let number_of_adapters: Adl2AdapterNumberOfAdaptersGet =
                resolve(module, "ADL2_Adapter_NumberOfAdapters_Get")?;
            let overdrive_caps: Adl2OverdriveCaps = resolve(module, "ADL2_Overdrive_Caps")?;
            let query_pmlog: Adl2NewQueryPmLogDataGet =
                resolve(module, "ADL2_New_QueryPMLogData_Get")?;
            let asic_family_type_get: Option<Adl2AdapterAsicFamilyTypeGet> =
                resolve(module, "ADL2_Adapter_ASICFamilyType_Get");

            let mut context: *mut std::ffi::c_void = std::ptr::null_mut();
            // `1` requests enumeration of connected adapters only.
            let status = unsafe { create(adl_malloc, 1, &mut context) };
            if status != ADL_OK || context.is_null() {
                return None;
            }

            Some(Self {
                _module: module,
                context,
                number_of_adapters,
                overdrive_caps,
                query_pmlog,
                asic_family_type_get,
                confirmed_index: None,
                confirmed_family: None,
                chosen_index: None,
                last_scan: None,
            })
        }

        pub(crate) fn open() -> Option<Self> {
            let wide = adl_dll_path()?;
            let module = unsafe {
                LoadLibraryExW(
                    PCWSTR::from_raw(wide.as_ptr()),
                    HANDLE(std::ptr::null_mut()),
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            }
            .ok()?;
            match Self::open_with_module(module) {
                Some(runtime) => Some(runtime),
                None => {
                    unsafe {
                        let _ = FreeLibrary(module);
                    }
                    None
                }
            }
        }

        /// One PMLog read through a padded buffer: the pointer is derived
        /// from the whole buffer, and the driver's status is validated
        /// before anything is copied out.
        fn read_pmlog(&self, index: c_int) -> Option<AdlPmLogDataOutput> {
            // Stack-local padded buffer (same 2052-byte output layout and
            // headroom as before); no heap Box / fresh memset per sample.
            let mut buffer = AdlPmLogDataBuffer::default();
            // Pointer derived from the whole padded buffer, not from the
            // `output` field alone, so headroom stays in bounds.
            let output =
                &mut buffer as *mut AdlPmLogDataBuffer as *mut AdlPmLogDataOutput;
            let status = unsafe { (self.query_pmlog)(self.context, index, output) };
            if status != ADL_OK {
                return None;
            }
            buffer.validated().copied()
        }

        /// Rank candidates with `ADL2_Overdrive_Caps` (supported != 0 and
        /// version >= 7 first), but a successful PMLog read is the only
        /// capability test.
        fn scan_for_capable_adapter(&mut self) {
            self.last_scan = Some(Instant::now());
            self.chosen_index = None;
            self.confirmed_index = None;
            self.confirmed_family = None;

            let mut count: c_int = 0;
            if unsafe { (self.number_of_adapters)(self.context, &mut count) } != ADL_OK || count <= 0
            {
                return;
            }

            let mut preferred: Vec<c_int> = Vec::new();
            let mut fallback: Vec<c_int> = Vec::new();
            for index in 0..count {
                let (mut supported, mut _enabled, mut version) = (0, 0, 0);
                let status = unsafe {
                    (self.overdrive_caps)(
                        self.context,
                        index,
                        &mut supported,
                        &mut _enabled,
                        &mut version,
                    )
                };
                if status == ADL_OK && supported != 0 && version >= MIN_OVERDRIVE_VERSION {
                    preferred.push(index);
                } else {
                    fallback.push(index);
                }
            }

            for index in preferred.into_iter().chain(fallback) {
                if self.read_pmlog(index).and_then(|o| extract(&o)).is_some() {
                    self.chosen_index = Some(index);
                    return;
                }
            }
        }

        /// `ADL2_Adapter_ASICFamilyType_Get` on the chosen index; missing
        /// entry point or failed call => `Unknown`. Only a successful
        /// query sets `confirmed_*`;
        /// a failure touches neither, so a transient error cannot confirm
        /// a previous adapter's family for this index.
        fn adapter_family(&mut self, index: c_int) -> AdlAsicFamily {
            if self.confirmed_index == Some(index) {
                if let Some(family) = self.confirmed_family {
                    return family;
                }
            }
            let family = self.asic_family_type_get.and_then(|get| {
                let (mut types, mut valids) = (0, 0);
                let status = unsafe { get(self.context, index, &mut types, &mut valids) };
                (status == ADL_OK).then_some(AdlAsicFamily::from_adl(types, valids))
            });
            let Some(family) = family else {
                return AdlAsicFamily::Unknown;
            };
            self.confirmed_index = Some(index);
            self.confirmed_family = Some(family);
            family
        }

        pub(crate) fn sample_for(&mut self, vram_total_gb: f64) -> Option<AdlReadout> {
            let due_for_scan = match (self.chosen_index, self.last_scan) {
                // Never scanned.
                (_, None) => true,
                // A previous scan found nothing; retry on the slow interval
                // rather than giving up for the life of the process.
                (None, Some(at)) => at.elapsed() >= RESCAN_INTERVAL,
                (Some(_), _) => false,
            };
            if due_for_scan {
                self.scan_for_capable_adapter();
            }

            let index = self.chosen_index?;
            let output = match self.read_pmlog(index) {
                Some(output) => output,
                None => {
                    // The cached index stopped answering: drop it and
                    // restart the RESCAN_INTERVAL throttle, so a rescan
                    // happens after 60 s instead of failing forever
                    // (and without rescanning on every poll).
                    self.chosen_index = None;
                    self.last_scan = Some(Instant::now());
                    return None;
                }
            };

            let Some(mut readout) = extract(&output) else {
                self.chosen_index = None;
                self.last_scan = Some(Instant::now());
                return None;
            };
            // APU power guard: withhold board power for integrated adapters,
            // or for an unknown family with a small VRAM carve-out.
            match self.adapter_family(index) {
                AdlAsicFamily::Integrated => readout.power_w = None,
                AdlAsicFamily::Unknown if vram_total_gb < 1.0 => readout.power_w = None,
                _ => {}
            }
            Some(readout)
        }
    }
}

#[cfg(windows)]
use win::AdlRuntime;

#[cfg(windows)]
static RUNTIME: OnceLock<Mutex<Option<AdlRuntime>>> = OnceLock::new();

#[cfg(windows)]
static LAST_OPEN_FAIL: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-1);

#[cfg(windows)]
fn runtime_lock() -> &'static Mutex<Option<AdlRuntime>> {
    RUNTIME.get_or_init(|| Mutex::new(None))
}

#[cfg(windows)]
fn open_runtime() -> Option<AdlRuntime> {
    AdlRuntime::open()
}

#[cfg(windows)]
fn tick_ms() -> i64 {
    use windows::Win32::System::SystemInformation::GetTickCount64;
    (unsafe { GetTickCount64() }) as i64
}

#[cfg(windows)]
fn open_latched(now: i64) -> bool {
    let last = LAST_OPEN_FAIL.load(std::sync::atomic::Ordering::SeqCst);
    last >= 0 && now.saturating_sub(last) < 60_000
}

// ---------------------------------------------------------------------------
// Public API

/// Take one PMLog sample with an APU power guard keyed on total VRAM (GB).
/// `Unknown` family + `vram_total_gb < 1.0` drops `power_w`.
#[cfg(windows)]
pub fn sample_for(vram_total_gb: f64) -> Option<AdlReadout> {
    // Check the open-failure latch before taking the runtime lock.
    {
        let now = tick_ms();
        if open_latched(now) {
            return None;
        }
    }
    let mut guard = match runtime_lock().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    let runtime = match guard.as_mut() {
        Some(r) => r,
        None => {
            let now = tick_ms();
            if open_latched(now) {
                return None;
            }
            match open_runtime() {
                Some(r) => {
                    *guard = Some(r);
                    guard.as_mut().unwrap()
                }
                None => {
                    LAST_OPEN_FAIL.store(now, std::sync::atomic::Ordering::SeqCst);
                    return None;
                }
            }
        }
    };
    runtime.sample_for(vram_total_gb)
}

#[cfg(not(windows))]
pub fn sample_for(_vram_total_gb: f64) -> Option<AdlReadout> {
    None
}

// ---------------------------------------------------------------------------
// Unit tests (pure extraction, no driver required)

#[cfg(test)]
mod tests {
    use super::*;

    fn table(entries: &[(usize, i32)]) -> AdlPmLogDataOutput {
        let mut output = AdlPmLogDataOutput::default();
        for (index, value) in entries {
            output.sensors[*index].supported = 1;
            output.sensors[*index].value = *value;
        }
        output
    }

    #[test]
    fn realistic_readout_extracts_all_fields() {
        let output = table(&[
            (ADL_TEMP_EDGE, 62),
            (3, 70),
            (ADL_TEMP_HOTSPOT, 81),
            (ADL_FAN_RPM, 1450),
            (ADL_ACTIVITY_GFX, 97),
            (ADL_BOARD_POWER, 310),
        ]);
        let r = extract(&output).expect("realistic readout must extract");
        assert_eq!(r.temperature_c, Some(62.0));
        assert_eq!(r.power_w, Some(310.0));
        assert_eq!(r.fan_rpm, Some(1450));
        assert_eq!(r.activity_gfx_pct, Some(97.0));
    }

    #[test]
    fn unsupported_and_absurd_values_yield_empty() {
        // All entries unsupported.
        assert!(extract(&AdlPmLogDataOutput::default()).is_none());
        // Supported flags with absurd values are rejected.
        let output = table(&[
            (ADL_TEMP_EDGE, 2400),
            (ADL_ASIC_POWER, 99_999),
            (ADL_FAN_RPM, 250_000),
            (ADL_ACTIVITY_GFX, 5_000),
        ]);
        assert!(extract(&output).is_none(), "got {:?}", extract(&output));
    }

    #[test]
    fn board_power_outranks_asic_power() {
        let both = table(&[
            (ADL_BOARD_POWER, 355),
            (ADL_ASIC_POWER, 290),
            (ADL_GFX_POWER, 180),
        ]);
        assert_eq!(extract(&both).unwrap().power_w, Some(355.0));
        // Older parts publishing no BOARD_POWER still work.
        let older = table(&[(ADL_ASIC_POWER, 290), (ADL_GFX_POWER, 180)]);
        assert_eq!(extract(&older).unwrap().power_w, Some(290.0));
    }

    #[test]
    fn gfx_then_hotspot_fallback_when_edge_absent() {
        let gfx = table(&[(ADL_TEMP_GFX, 64), (ADL_TEMP_HOTSPOT, 88)]);
        assert_eq!(
            extract(&gfx).unwrap().temperature_c,
            Some(64.0)
        );
        let hotspot = table(&[(ADL_TEMP_HOTSPOT, 88)]);
        assert_eq!(
            extract(&hotspot).unwrap().temperature_c,
            Some(88.0)
        );
    }

    #[test]
    fn range_bounds_are_inclusive() {
        let output = table(&[
            (ADL_TEMP_EDGE, -40),
            (ADL_TEMP_EDGE, 150),
            (ADL_ACTIVITY_GFX, 100),
            (ADL_FAN_RPM, 0),
        ]);
        // Duplicate index: last write wins; both bounds are in range.
        let r = extract(&output).unwrap();
        assert_eq!(r.temperature_c, Some(150.0));
        assert_eq!(r.activity_gfx_pct, Some(100.0));
        assert_eq!(r.fan_rpm, Some(0));
    }
}
