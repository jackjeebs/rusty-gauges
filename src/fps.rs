//! Native ETW FPS counter. Windows-only real implementation; non-Windows
//! stubs return None. Counts Present::Start events (DXGI/D3D9) per PID.

#[cfg(not(windows))]
pub struct FpsCounter;

#[cfg(not(windows))]
impl FpsCounter {
    pub fn start() -> Self {
        Self
    }

    pub fn fps(&self, _pid: u32) -> Option<f32> {
        None
    }
}

#[cfg(not(windows))]
pub fn foreground_pid() -> Option<u32> {
    None
}

#[cfg(windows)]
mod win {
    use std::collections::{HashMap, VecDeque};
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::thread::JoinHandle;

    use windows::core::{GUID, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
    use windows::Win32::System::Diagnostics::Etw::{
        CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW,
        CONTROLTRACE_HANDLE, ENABLE_TRACE_PARAMETERS, ENABLE_TRACE_PARAMETERS_VERSION_2,
        EVENT_CONTROL_CODE_DISABLE_PROVIDER, EVENT_CONTROL_CODE_ENABLE_PROVIDER,
        EVENT_FILTER_DESCRIPTOR, EVENT_FILTER_EVENT_ID, EVENT_FILTER_TYPE_EVENT_ID, EVENT_RECORD,
        EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES,
        EVENT_TRACE_REAL_TIME_MODE, PROCESS_TRACE_MODE_EVENT_RECORD,
        PROCESS_TRACE_MODE_RAW_TIMESTAMP, PROCESS_TRACE_MODE_REAL_TIME, WNODE_FLAG_TRACED_GUID,
    };
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    const DXGI_GUID: GUID = GUID::from_u128(0xca11c036_0102_4a2d_a6ad_f03cfed5d3c9);
    const D3D9_GUID: GUID = GUID::from_u128(0x783aca0a_790e_4d7f_8451_aa850511c6b9);

    const SESSION_NAME: &str = "RustyGaugesFps";

    struct State {
        freq: i64,
        presents: HashMap<u32, VecDeque<i64>>,
        arrivals: HashMap<u32, i64>,
        event_count: u64,
    }

    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    static SESSION_HANDLE: AtomicI64 = AtomicI64::new(0);
    static SHUTDOWN: AtomicBool = AtomicBool::new(false);

    fn state() -> &'static Mutex<State> {
        STATE.get_or_init(|| {
            Mutex::new(State {
                freq: 0,
                presents: HashMap::new(),
                arrivals: HashMap::new(),
                event_count: 0,
            })
        })
    }

    #[repr(C)]
    struct SessionProps {
        props: EVENT_TRACE_PROPERTIES,
        name: [u16; 256],
    }

    fn make_session_props() -> SessionProps {
        let mut props: SessionProps = unsafe { std::mem::zeroed() };
        for (i, unit) in SESSION_NAME.encode_utf16().enumerate() {
            props.name[i] = unit;
        }
        // Remaining name entries stay NUL-terminated (zeroed).
        props.props.Wnode.BufferSize = std::mem::size_of::<SessionProps>() as u32;
        props.props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        props.props.Wnode.ClientContext = 1; // TIMESTAMP_TYPE_QPC
        props.props.LoggerNameOffset = std::mem::offset_of!(SessionProps, name) as u32;
        props.props.BufferSize = 64;
        props.props.MinimumBuffers = 32;
        props.props.MaximumBuffers = 1024;
        props.props.MaximumFileSize = 0;
        props.props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        // EnableFlags stays zeroed.
        props
    }

    struct ProviderFilter {
        _buf: Vec<u8>,
        descriptor: EVENT_FILTER_DESCRIPTOR,
        params: ENABLE_TRACE_PARAMETERS,
    }

    fn enable_provider(
        handle: CONTROLTRACE_HANDLE,
        guid: GUID,
        event_ids: &[u16],
    ) -> (bool, Box<ProviderFilter>) {
        if event_ids.is_empty() {
            return (
                false,
                Box::new(ProviderFilter {
                    _buf: Vec::new(),
                    descriptor: EVENT_FILTER_DESCRIPTOR::default(),
                    params: ENABLE_TRACE_PARAMETERS::default(),
                }),
            );
        }
        let count = event_ids.len() as u16;
        let total_size = std::mem::size_of::<EVENT_FILTER_EVENT_ID>() + (event_ids.len() - 1) * 2;
        let mut buf = vec![0u8; total_size];
        buf[std::mem::offset_of!(EVENT_FILTER_EVENT_ID, FilterIn)] = 1; // BOOLEAN TRUE
        buf[std::mem::offset_of!(EVENT_FILTER_EVENT_ID, Reserved)] = 0;
        let count_offset = std::mem::offset_of!(EVENT_FILTER_EVENT_ID, Count);
        buf[count_offset..count_offset + 2].copy_from_slice(&count.to_ne_bytes());
        let events_offset = std::mem::offset_of!(EVENT_FILTER_EVENT_ID, Events);
        for (i, &id) in event_ids.iter().enumerate() {
            let offset = events_offset + i * 2;
            buf[offset..offset + 2].copy_from_slice(&id.to_ne_bytes());
        }
        // Build in a Box and set the pointers only after the Vec is owned by
        // the Box: the heap allocation backing _buf (and the Box itself) is
        // then stable, so descriptor.Ptr / EnableFilterDesc cannot dangle
        // from a later move of the struct.
        let mut filter = Box::new(ProviderFilter {
            _buf: buf,
            descriptor: EVENT_FILTER_DESCRIPTOR::default(),
            params: ENABLE_TRACE_PARAMETERS::default(),
        });
        filter.descriptor = EVENT_FILTER_DESCRIPTOR {
            Ptr: filter._buf.as_ptr() as u64,
            Size: total_size as u32,
            Type: EVENT_FILTER_TYPE_EVENT_ID,
        };
        let desc_ptr: *mut EVENT_FILTER_DESCRIPTOR = &mut filter.descriptor;
        filter.params = ENABLE_TRACE_PARAMETERS {
            Version: ENABLE_TRACE_PARAMETERS_VERSION_2,
            EnableProperty: 0,
            ControlFlags: 0,
            SourceId: GUID::zeroed(),
            EnableFilterDesc: desc_ptr,
            FilterDescCount: 1,
        };
        let status = unsafe {
            EnableTraceEx2(
                handle,
                &guid,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                0,
                0,
                0,
                0,
                Some(&filter.params as *const _),
            )
        };
        (status == ERROR_SUCCESS, filter)
    }

    fn disable_provider(handle: CONTROLTRACE_HANDLE, guid: GUID) {
        unsafe {
            let _ = EnableTraceEx2(
                handle,
                &guid,
                EVENT_CONTROL_CODE_DISABLE_PROVIDER.0,
                0,
                0,
                0,
                0,
                None,
            );
        }
    }

    fn stop_session(handle: CONTROLTRACE_HANDLE) -> bool {
        let mut props = make_session_props();
        unsafe {
            ControlTraceW(
                handle,
                PCWSTR::null(),
                &mut props.props,
                EVENT_TRACE_CONTROL_STOP,
            ) == ERROR_SUCCESS
        }
    }

    /// Stale threshold in ticks: 2.5 seconds at `freq` ticks/sec.
    fn stale_after(freq: i64) -> i64 {
        (freq as f64 * 2.5) as i64
    }

    /// Remove every pid whose last arrival is missing or older than
    /// `stale_after` ticks relative to `now`, from both maps.
    fn evict_stale(guard: &mut State, now: i64, stale_after: i64) {
        let stale: Vec<u32> = guard
            .presents
            .keys()
            .copied()
            .filter(|pid_key| {
                guard
                    .arrivals
                    .get(pid_key)
                    .map_or(true, |&arrival| now - arrival > stale_after)
            })
            .collect();
        for pid_key in stale {
            guard.presents.remove(&pid_key);
            guard.arrivals.remove(&pid_key);
        }
    }

    unsafe extern "system" fn on_event(record: *mut EVENT_RECORD) {
        if record.is_null() {
            return;
        }
        let header = unsafe { &(*record).EventHeader };
        let is_present = (header.ProviderId == DXGI_GUID
            && matches!(header.EventDescriptor.Id, 0x002a | 0x0037)
            && header.EventDescriptor.Opcode == 1)
            || (header.ProviderId == D3D9_GUID
                && header.EventDescriptor.Id == 0x0001
                && header.EventDescriptor.Opcode == 1);
        if !is_present {
            return;
        }
        let mut now: i64 = 0;
        let arrival = if unsafe { QueryPerformanceCounter(&mut now) }.is_ok() {
            Some(now)
        } else {
            None
        };
        let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
        guard.event_count = guard.event_count.wrapping_add(1);
        let deque = guard.presents.entry(header.ProcessId).or_default();
        deque.push_back(header.TimeStamp);
        while deque.len() > 2048 {
            deque.pop_front();
        }
        if let Some(now) = arrival {
            guard.arrivals.insert(header.ProcessId, now);
        }
        if guard.event_count % 4096 == 0 && guard.freq > 0 {
            if let Some(now) = arrival {
                let stale = stale_after(guard.freq);
                evict_stale(&mut guard, now, stale);
            }
        }
    }

    fn run_etw() {
        let mut freq: i64 = 0;
        if unsafe { QueryPerformanceFrequency(&mut freq) }.is_ok() && freq > 0 {
            let mut guard = state().lock().unwrap_or_else(|e| e.into_inner());
            guard.freq = freq;
        }

        loop {
            if SHUTDOWN.load(Ordering::SeqCst) {
                break;
            }
            // A successful ProcessTrace (session ended) is not shutdown:
            // retry unless Drop set SHUTDOWN.
            let _ = run_session();
            if SHUTDOWN.load(Ordering::SeqCst) {
                break;
            }
            let mut remaining = std::time::Duration::from_secs(30);
            while remaining > std::time::Duration::ZERO && !SHUTDOWN.load(Ordering::SeqCst) {
                let slice = remaining.min(std::time::Duration::from_millis(100));
                std::thread::sleep(slice);
                remaining -= slice;
            }
        }
    }

    fn run_session() -> bool {
        let mut handle = CONTROLTRACE_HANDLE::default();
        let mut props = make_session_props();
        let name_ptr = props.name.as_ptr();
        let stop_by_name = || {
            let mut stale_props = make_session_props();
            unsafe {
                let _ = ControlTraceW(
                    CONTROLTRACE_HANDLE::default(),
                    PCWSTR::from_raw(name_ptr),
                    &mut stale_props.props,
                    EVENT_TRACE_CONTROL_STOP,
                );
            }
        };
        stop_by_name();
        let first = unsafe { StartTraceW(&mut handle, PCWSTR::from_raw(name_ptr), &mut props.props) };
        if first != ERROR_SUCCESS {
            stop_by_name();
            let retry = unsafe {
                StartTraceW(&mut handle, PCWSTR::from_raw(name_ptr), &mut props.props)
            };
            if retry != ERROR_SUCCESS {
                return false;
            }
        }
        SESSION_HANDLE.store(handle.Value as i64, Ordering::SeqCst);

        // Keep the filter Boxes alive until ProcessTrace returns; their
        // buffers back the descriptors/params passed to EnableTraceEx2.
        let (dxgi_ok, _dxgi_filter) = enable_provider(handle, DXGI_GUID, &[0x002a, 0x0037]);
        let (d3d9_ok, _d3d9_filter) = enable_provider(handle, D3D9_GUID, &[0x0001]);
        if !dxgi_ok && !d3d9_ok {
            let _ = stop_session(handle);
            SESSION_HANDLE.store(0, Ordering::SeqCst);
            return false;
        }

        let mut logfile: EVENT_TRACE_LOGFILEW = unsafe { std::mem::zeroed() };
        logfile.LoggerName = PWSTR(name_ptr as *mut u16);
        logfile.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_EVENT_RECORD
            | PROCESS_TRACE_MODE_RAW_TIMESTAMP
            | PROCESS_TRACE_MODE_REAL_TIME;
        logfile.Anonymous2.EventRecordCallback = Some(on_event);
        logfile.Context = std::ptr::null_mut();
        let trace_handle = unsafe { OpenTraceW(&mut logfile) };
        if trace_handle.Value == u64::MAX {
            // INVALID_PROCESSTRACE_HANDLE
            disable_provider(handle, DXGI_GUID);
            disable_provider(handle, D3D9_GUID);
            let _ = stop_session(handle);
            SESSION_HANDLE.store(0, Ordering::SeqCst);
            return false;
        }

        let trace_status = unsafe { ProcessTrace(&[trace_handle], None, None) };
        // WIN32_ERROR 0 == success; non-zero means the trace failed, so
        // clean up like the OpenTrace failure path and return false so
        // the 30 s retry loop in run_etw continues.
        let ok = trace_status == WIN32_ERROR(0);
        disable_provider(handle, DXGI_GUID);
        disable_provider(handle, D3D9_GUID);
        let _ = stop_session(handle);
        unsafe {
            let _ = CloseTrace(trace_handle);
        }
        SESSION_HANDLE.store(0, Ordering::SeqCst);
        ok
    }

    fn fps_from_timestamps(events: &[i64], freq: i64) -> Option<f32> {
        if freq <= 0 || events.len() < 2 {
            return None;
        }
        let first = *events.first()?;
        let last = *events.last()?;
        if last <= first {
            return None;
        }
        Some((events.len() - 1) as f32 * freq as f32 / (last - first) as f32)
    }

    pub struct FpsCounter {
        handle: Option<JoinHandle<()>>,
    }

    impl FpsCounter {
        pub fn start() -> Self {
            SHUTDOWN.store(false, Ordering::SeqCst);
            Self {
                handle: Some(std::thread::spawn(run_etw)),
            }
        }

        pub fn fps(&self, pid: u32) -> Option<f32> {
            let mutex = STATE.get()?;
            let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
            if guard.freq <= 0 {
                return None;
            }
            let Some(deque) = guard.presents.get(&pid) else {
                return None;
            };
            if deque.len() < 2 {
                return None;
            }
            let mut now: i64 = 0;
            if unsafe { QueryPerformanceCounter(&mut now) }.is_err() {
                return None;
            }
            let stale = stale_after(guard.freq);
            let Some(&last_arrival) = guard.arrivals.get(&pid) else {
                return None;
            };
            if now - last_arrival > stale {
                guard.presents.remove(&pid);
                guard.arrivals.remove(&pid);
                return None;
            }
            let start = deque.len().saturating_sub(90);
            let window: Vec<i64> = deque.iter().skip(start).copied().collect();
            let freq = guard.freq;
            let result = fps_from_timestamps(&window, freq);
            if guard.presents.len() > 32 {
                evict_stale(&mut guard, now, stale);
            }
            result
        }
    }

    impl Drop for FpsCounter {
        fn drop(&mut self) {
            SHUTDOWN.store(true, Ordering::SeqCst);
            let handle_val = SESSION_HANDLE.load(Ordering::SeqCst);
            if handle_val != 0 {
                let session_handle = CONTROLTRACE_HANDLE {
                    Value: handle_val as u64,
                };
                let stopped = stop_session(session_handle);
                SESSION_HANDLE.store(0, Ordering::SeqCst);
                if let Some(handle) = self.handle.take() {
                    if stopped {
                        let _ = handle.join();
                    } else {
                        // Do not block exit on a session that would not stop.
                        std::mem::forget(handle);
                    }
                }
            } else if let Some(handle) = self.handle.take() {
                // Session handle not published yet (thread still starting or already
                // failed). Process exit reclaims the thread; never join a thread that
                // may be about to block in ProcessTrace.
                std::mem::forget(handle);
            }
        }
    }

    pub fn foreground_pid() -> Option<u32> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return None;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
            if pid == 0 {
                return None;
            }
            Some(pid)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::fps_from_timestamps;

        #[test]
        fn ninety_events_at_90_fps() {
            let freq: i64 = 9000;
            let events: Vec<i64> = (0..90).map(|i| i * (freq / 90)).collect();
            let rate = fps_from_timestamps(&events, freq).expect("rate");
            assert!((rate - 90.0).abs() < 0.5, "rate={rate}");
        }

        #[test]
        fn thirty_one_events_at_30_fps() {
            let freq: i64 = 9000;
            let events: Vec<i64> = (0..31).map(|i| i * (freq / 30)).collect();
            let rate = fps_from_timestamps(&events, freq).expect("rate");
            assert!((rate - 30.0).abs() < 0.5, "rate={rate}");
        }

        #[test]
        fn fewer_than_two_events_returns_none() {
            assert_eq!(fps_from_timestamps(&[], 9000), None);
            assert_eq!(fps_from_timestamps(&[1000], 9000), None);
        }

        #[test]
        fn duplicate_timestamps_return_none() {
            assert_eq!(fps_from_timestamps(&[1000, 1000, 1000], 9000), None);
        }

        #[test]
        fn delivery_lag_offset_does_not_change_rate() {
            let freq: i64 = 9000;
            let events: Vec<i64> = (0..90).map(|i| i * (freq / 90)).collect();
            let offset = 2 * freq; // 2 s delivery lag
            let shifted: Vec<i64> = events.iter().map(|t| t + offset).collect();
            let unshifted = fps_from_timestamps(&events, freq).expect("unshifted rate");
            let shifted_rate = fps_from_timestamps(&shifted, freq).expect("shifted rate");
            assert!(
                (shifted_rate - unshifted).abs() < 0.5,
                "shifted={shifted_rate} unshifted={unshifted}"
            );
            assert!((shifted_rate - 90.0).abs() < 0.5, "rate={shifted_rate}");
        }
    }
}

#[cfg(windows)]
pub use win::{foreground_pid, FpsCounter};
