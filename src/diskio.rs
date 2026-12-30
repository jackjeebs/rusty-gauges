//! Disk I/O read/write bytes per second via the Windows Performance Data Helper (PDH).
//!
//! Queries `\LogicalDisk(*)\Disk Read Bytes/sec` and `\LogicalDisk(*)\Disk Write Bytes/sec`
//! and joins the per-instance samples. Instance names are drive letters like "C:". Non-Windows targets provide a stub that always
//! samples an empty vector. All failures return an empty vector; never panics.

use std::collections::HashMap;

pub struct DiskIo {
    #[cfg(windows)]
    query: crate::pdh::PdhQuery,
}

#[cfg(windows)]
use windows::Win32::System::Performance::PdhCollectQueryData;

#[cfg(windows)]
impl DiskIo {
    pub fn new() -> Option<Self> {
        let query = unsafe { crate::pdh::open_query(&[r"\LogicalDisk(*)\Disk Read Bytes/sec", r"\LogicalDisk(*)\Disk Write Bytes/sec"]) }?;
        Some(Self { query })
    }

    pub fn sample(&self) -> Vec<(String, f64, f64)> {
        if unsafe { PdhCollectQueryData(self.query.query()) } != 0 {
            return Vec::new();
        }
        let Some(read_handle) = self.query.handle(0) else {
            return Vec::new();
        };
        let Some(write_handle) = self.query.handle(1) else {
            return Vec::new();
        };
        let reads = unsafe { crate::pdh::fetch_counter(read_handle) };
        let writes = unsafe { crate::pdh::fetch_counter(write_handle) };
        let write_map: HashMap<&str, f64> =
            writes.iter().map(|(name, value)| (name.as_str(), *value)).collect();
        reads
            .into_iter()
            .filter_map(|(name, read_bps)| {
                let write_bps = *write_map.get(name.as_str())?;
                Some((name, read_bps, write_bps))
            })
            .collect()
    }
}

#[cfg(not(windows))]
impl DiskIo {
    pub fn new() -> Option<Self> {
        None
    }

    pub fn sample(&self) -> Vec<(String, f64, f64)> {
        Vec::new()
    }
}
