//! Shared PDH formatted-counter fetching for disk I/O and GPU counters.
//!
//! Non-Windows targets provide no implementation; callers only use this on Windows.

#[cfg(windows)]
use std::ptr;

#[cfg(windows)]
use windows::Win32::System::Performance::{
    PdhGetFormattedCounterArrayW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA,
};

#[cfg(windows)]
thread_local! {
    static SCRATCH: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(Vec::new());
}

/// RAII owner of a PDH query and its counter handles. Dropping closes
/// the query via `PdhCloseQuery`.
#[cfg(windows)]
pub(crate) struct PdhQuery {
    query: isize,
    handles: Vec<isize>,
}

#[cfg(windows)]
impl PdhQuery {
    pub(crate) fn query(&self) -> isize {
        self.query
    }

    pub(crate) fn handle(&self, index: usize) -> Option<isize> {
        self.handles.get(index).copied()
    }
}

#[cfg(windows)]
impl Drop for PdhQuery {
    fn drop(&mut self) {
        unsafe {
            use windows::Win32::System::Performance::PdhCloseQuery;
            let _ = PdhCloseQuery(self.query);
        }
    }
}

#[cfg(windows)]
pub(crate) unsafe fn open_query(paths: &[&str]) -> Option<PdhQuery> {
    use windows::Win32::System::Performance::{PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhOpenQueryW};
    let mut query: isize = 0;
    if PdhOpenQueryW(windows::core::PCWSTR::null(), 0, &mut query) != 0 {
        return None;
    }
    let mut handles = Vec::with_capacity(paths.len());
    for path in paths {
        let mut handle: isize = 0;
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        if PdhAddEnglishCounterW(query, windows::core::PCWSTR(wide.as_ptr()), 0, &mut handle) != 0 {
            let _ = PdhCloseQuery(query);
            return None;
        }
        handles.push(handle);
    }
    if PdhCollectQueryData(query) != 0 {
        let _ = PdhCloseQuery(query);
        return None;
    }
    Some(PdhQuery { query, handles })
}

/// Probe then fill the scratch buffer, re-probing only when the fill
/// reports `PDH_MORE_DATA`. Returns `(item_count, filled_len)` from the
/// fill call on success, or `None` on any failure.
#[cfg(windows)]
unsafe fn fill_scratch(counter: isize, buf: &mut Vec<u8>) -> Option<(usize, usize)> {
    for _ in 0..2 {
        let mut buf_size: u32 = 0;
        let mut item_count: u32 = 0;
        let status = PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buf_size,
            &mut item_count,
            None,
        );
        if status != PDH_MORE_DATA {
            return None;
        }
        if buf_size == 0 || buf_size > 16 * 1024 * 1024 {
            return None;
        }
        let needed = buf_size as usize;
        // Grow only when the probe size exceeds what is already allocated;
        // extending `len` within existing capacity performs no allocation.
        if buf.len() < needed {
            buf.resize(needed, 0);
        }
        let status = PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut buf_size,
            &mut item_count,
            Some(buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
        );
        if status == 0 {
            return Some((item_count as usize, buf_size as usize));
        }
        if status != PDH_MORE_DATA {
            return None;
        }
        // Insufficient buffer: loop to re-probe for the new size.
    }
    None
}

/// Fill the scratch buffer and walk exactly `item_count` formatted-counter
/// items from the fill call, returning `((name_ptr, value), (base, limit))`
/// for items whose status is OK and whose name pointer lies inside the
/// filled region. Preserves buffer order. The `(base, limit)` range is the
/// filled region (`base` + fill `buf_size`), not `buf.len()`.
#[cfg(windows)]
unsafe fn collect_counter_items(counter: isize) -> (Vec<(usize, f64)>, (usize, usize)) {
    SCRATCH.with(|cell| {
        let mut buf = cell.borrow_mut();
        let (item_count, filled_len) = match unsafe { fill_scratch(counter, &mut buf) } {
            Some(v) => v,
            None => return (Vec::new(), (0, 0)),
        };
        let item_size = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let base = buf.as_ptr() as usize;
        let limit = base + filled_len;
        let mut out = Vec::new();
        for idx in 0..item_count {
            let Some(offset) = idx.checked_mul(item_size) else {
                break;
            };
            if offset + item_size > filled_len {
                break;
            }
            let item = ptr::read_unaligned(buf.as_ptr().add(offset) as *const PDH_FMT_COUNTERVALUE_ITEM_W);
            let name_ptr: *mut u16 = item.szName.0;
            if item.FmtValue.CStatus == 0 && !name_ptr.is_null() {
                let np = name_ptr as usize;
                if np >= base && np < limit {
                    out.push((np, item.FmtValue.Anonymous.doubleValue));
                }
            }
        }
        (out, (base, limit))
    })
}

/// Shared row-walker: collect items once, then visit each `(name_ptr, value)`
/// with the filled region's `limit` for in-place UTF-16 reads.
#[cfg(windows)]
unsafe fn walk_counter_items(counter: isize, mut visit: impl FnMut(*mut u16, f64, usize)) {
    let (items, (_base, limit)) = unsafe { collect_counter_items(counter) };
    for (np, value) in items {
        visit(np as *mut u16, value, limit);
    }
}

/// Bounded UTF-16 read at byte offset `pos`; `None` when the 2-byte unit
/// would cross `limit`.
#[cfg(windows)]
unsafe fn read_u16(pos: usize, limit: usize) -> Option<u16> {
    if pos.checked_add(2).is_some_and(|end| end <= limit) {
        Some(ptr::read_unaligned(pos as *const u16))
    } else {
        None
    }
}

/// Scan the UTF-16 bytes at `name_ptr` (bounded by `limit` and NUL) for
/// the literal `engtype_3D`, with no allocation.
#[cfg(windows)]
unsafe fn contains_engtype_3d(name_ptr: *mut u16, limit: usize) -> bool {
    const NEEDLE: [u16; 10] = [b'e' as u16, b'n' as u16, b'g' as u16, b't' as u16, b'y' as u16, b'p' as u16, b'e' as u16, b'_' as u16, b'3' as u16, b'D' as u16];
    let mut p = name_ptr as usize;
    while let Some(w) = read_u16(p, limit) {
        if w == 0 {
            return false;
        }
        if w == NEEDLE[0] {
            let mut matched = true;
            for (i, &want) in NEEDLE.iter().enumerate() {
                if read_u16(p + i * 2, limit) != Some(want) {
                    matched = false;
                    break;
                }
            }
            if matched {
                return true;
            }
        }
        p += 2;
    }
    false
}

#[cfg(windows)]
pub(crate) unsafe fn fetch_counter(counter: isize) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    unsafe {
        walk_counter_items(counter, |name_ptr, value, limit| {
            let Some(name) = read_wide_string(name_ptr, limit) else {
                return;
            };
            // read_wide_string returns None on empty, so no is_empty check.
            if name == "_Total" {
                return;
            }
            out.push((name, value));
        });
    }
    out
}

/// Parse one `_`-delimited token at `p` (a UTF-16 byte offset within the
/// buffer) as a `0x`-prefixed hex value. Returns the value and the byte
/// offset of the terminating `_` or NUL.
#[cfg(windows)]
unsafe fn parse_hex_token(p: usize, limit: usize) -> Option<(u32, usize)> {
    if read_u16(p, limit)? != b'0' as u16 {
        return None;
    }
    let prefix = read_u16(p + 2, limit)?;
    if prefix != b'x' as u16 && prefix != b'X' as u16 {
        return None;
    }
    let mut pos = p + 4;
    let mut value: u32 = 0;
    let mut digits = 0;
    loop {
        let w = read_u16(pos, limit)?;
        if w == 0 || w == b'_' as u16 {
            break;
        }
        let digit = match w {
            48..=57 => (w - 48) as u32,
            97..=102 => (w - 97 + 10) as u32,
            65..=70 => (w - 65 + 10) as u32,
            _ => return None,
        };
        value = value.checked_mul(16)?.checked_add(digit)?;
        digits += 1;
        pos += 2;
    }
    if digits == 0 {
        return None;
    }
    Some((value, pos))
}

/// Parse the `luid_0x..._0x...` tokens directly from the UTF-16 bytes of a
/// counter instance name, with no `Vec<u16>`/`String` allocation.
#[cfg(windows)]
unsafe fn parse_luid_from_wide(name_ptr: *mut u16, limit: usize) -> Option<(i32, i16)> {
    let mut p = name_ptr as usize;
    loop {
        let tok_start = p;
        while let Some(w) = read_u16(p, limit) {
            if w == 0 || w == b'_' as u16 {
                break;
            }
            p += 2;
        }
        let tok_len = (p - tok_start) / 2;
        let is_luid = tok_len == 4
            && read_u16(tok_start, limit) == Some(b'l' as u16)
            && read_u16(tok_start + 2, limit) == Some(b'u' as u16)
            && read_u16(tok_start + 4, limit) == Some(b'i' as u16)
            && read_u16(tok_start + 6, limit) == Some(b'd' as u16);
        // `read_u16(p)` is the terminator (`_`, NUL, or out-of-bounds).
        match read_u16(p, limit) {
            Some(95) => {
                if is_luid {
                    let (v1, after1) = parse_hex_token(p + 2, limit)?;
                    if read_u16(after1, limit) != Some(b'_' as u16) {
                        return None;
                    }
                    let (v2, _after2) = parse_hex_token(after1 + 2, limit)?;
                    return Some((v1 as i32, v2 as i16));
                }
                p += 2;
            }
            _ => return None,
        }
    }
}

/// Like `fetch_counter`, but parses the LUID key in place from the raw
/// counter-block buffer and returns `((low, high), value, is_engtype_3d)` rows.
/// The 3D flag is set when the instance name contains `engtype_3D`
/// (GPU Engine instances are `..._engtype_3D`, `..._engtype_copy`, etc.).
/// Callers for non-engine counters ignore the flag.
#[cfg(windows)]
pub(crate) unsafe fn fetch_counter_luid(counter: isize) -> Vec<((i32, i16), f64, bool)> {
    let mut out = Vec::new();
    unsafe {
        walk_counter_items(counter, |name_ptr, value, limit| {
            if let Some(key) = parse_luid_from_wide(name_ptr, limit) {
                let is_3d = contains_engtype_3d(name_ptr, limit);
                out.push((key, value, is_3d));
            }
        });
    }
    out
}

#[cfg(windows)]
unsafe fn read_wide_string(ptr: *mut u16, limit: usize) -> Option<String> {
    let mut chars = Vec::new();
    let mut p = ptr as usize;
    while let Some(w) = read_u16(p, limit) {
        if w == 0 {
            break;
        }
        chars.push(w);
        p += 2;
    }
    if chars.is_empty() {
        return None;
    }
    String::from_utf16(&chars).ok()
}
