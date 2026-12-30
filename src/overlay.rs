//! Overlay window utilities. Non-Windows gets no-op stubs.

#[cfg(not(windows))]
use windows::Win32::Foundation::HWND;
#[cfg(not(windows))]
pub fn main_window() -> Option<HWND> {
    None
}

#[cfg(not(windows))]
pub fn set_click_through(on: bool) {}
#[cfg(not(windows))]
pub fn set_taskbar_visible(_visible: bool) {}
#[cfg(not(windows))]
pub fn set_autostart(enabled: bool) {}
#[cfg(not(windows))]
pub fn clamp_position(x: f32, y: f32, _w: f32, _h: f32) -> (f32, f32) {
    (x, y)
}
#[cfg(not(windows))]
pub fn clamp_window_to_screen() {}
#[cfg(not(windows))]
pub fn shift_window_randomly(_state: &mut u64, _anchor: &mut Option<(i32, i32)>) -> bool {
    false
}
#[cfg(not(windows))]
pub fn window_origin() -> Option<(i32, i32)> {
    None
}
#[cfg(not(windows))]
pub fn set_layout_scale(_sx: f32, _sy: f32, _zoom: f32, _ppp: f32) {}
#[cfg(not(windows))]
pub fn virtual_screen_bounds() -> Option<(i32, i32, i32, i32)> {
    None
}
#[cfg(not(windows))]
pub fn install_pin_hook() {}
#[cfg(not(windows))]
pub fn pin_toggle_pending() -> usize {
    0
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{HWND, BOOL, LPARAM, LRESULT, WPARAM, WIN32_ERROR, RECT, POINT};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::System::Registry::{
        RegOpenKeyExW, RegSetValueExW, RegDeleteValueW, RegCloseKey, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_SHIFT};
    use windows::Win32::Graphics::Gdi::InvalidateRect;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::ITaskbarList;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindow, IsIconic, SetWindowPos,
        SWP_NOSIZE, GWL_EXSTYLE, WS_EX_TRANSPARENT, WS_EX_LAYERED,
        GetWindowLongPtrW, SetWindowLongPtrW, GetWindowRect, GetSystemMetrics, HWND_TOP,
        SWP_NOZORDER, SWP_NOMOVE, SWP_NOACTIVATE, SWP_FRAMECHANGED, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SetWindowsHookExW,
        CallNextHookEx, WH_MOUSE_LL, WM_RBUTTONDOWN, HHOOK,
    };
    use windows::core::w;

    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::mem;

    static FOUND: AtomicUsize = AtomicUsize::new(0);
    static CACHED_HWND: AtomicUsize = AtomicUsize::new(0);
    static PIN_TOGGLE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static PIN_HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
    static SCALE_X: AtomicUsize = AtomicUsize::new(1.0f32.to_bits() as usize);
    static SCALE_Y: AtomicUsize = AtomicUsize::new(1.0f32.to_bits() as usize);
    static SCALE_ZOOM: AtomicUsize = AtomicUsize::new(1.0f32.to_bits() as usize);
    static SCALE_PPP: AtomicUsize = AtomicUsize::new(1.0f32.to_bits() as usize);
    // windows 0.58 `ITaskbarList` is not `Send`/`Sync` (`IUnknown` wraps
    // `NonNull`), so a bare `OnceLock<ITaskbarList>` static cannot compile.
    // It is only ever created and used on the UI thread (this is called
    // from the main loop), so wrap it to allow `OnceLock` caching.
    struct TaskbarListHandle(ITaskbarList);
    unsafe impl Send for TaskbarListHandle {}
    unsafe impl Sync for TaskbarListHandle {}
    static TASKBAR_LIST: std::sync::OnceLock<TaskbarListHandle> = std::sync::OnceLock::new();
    // CLSID_TaskbarList, verified against winit 0.30.13
    // platform_impl/windows/definitions.rs and windows 0.58
    // Win32/UI/Shell `TaskbarList` (0x56fdf344_fd6d_11d0_958a_006097c9a090).
    const CLSID_TASKBAR_LIST: windows::core::GUID =
        windows::core::GUID::from_u128(0x56fdf344_fd6d_11d0_958a_006097c9a090);

    pub fn set_layout_scale(sx: f32, sy: f32, zoom: f32, ppp: f32) {
        SCALE_X.store(sx.to_bits() as usize, Ordering::SeqCst);
        SCALE_Y.store(sy.to_bits() as usize, Ordering::SeqCst);
        SCALE_ZOOM.store(zoom.to_bits() as usize, Ordering::SeqCst);
        SCALE_PPP.store(ppp.to_bits() as usize, Ordering::SeqCst);
    }

    fn is_main_window(hwnd: HWND) -> bool {
        unsafe {
            let mut buf = [0u16; 64];
            let len = GetWindowTextW(hwnd, &mut buf);
            if len <= 0 {
                return false;
            }
            let len = (len as usize).min(64);
            String::from_utf16_lossy(&buf[..len]).trim_end_matches('\0') == "Rusty Gauges"
        }
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, _lparam: LPARAM) -> BOOL {
        if IsWindow(hwnd).as_bool() {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut u32));
            if pid == GetCurrentProcessId() && is_main_window(hwnd) {
                FOUND.store(hwnd.0 as usize, Ordering::SeqCst);
                return BOOL(0);
            }
        }
        BOOL(1)
    }

    pub fn main_window() -> Option<HWND> {
        let cached = CACHED_HWND.load(Ordering::SeqCst);
        if cached != 0 {
            let hwnd = HWND(cached as *mut std::ffi::c_void);
            let mut pid: u32 = 0;
            let valid = unsafe {
                IsWindow(hwnd).as_bool()
                    && {
                        GetWindowThreadProcessId(hwnd, Some(&mut pid));
                        pid == GetCurrentProcessId() && is_main_window(hwnd)
                    }
            };
            if valid {
                return Some(hwnd);
            }
        }
        FOUND.store(0, Ordering::SeqCst);
        let _ = unsafe { EnumWindows(Some(enum_proc), LPARAM(0)) };
        let v = FOUND.load(Ordering::SeqCst);
        CACHED_HWND.store(v, Ordering::SeqCst);
        if v != 0 {
            Some(HWND(v as *mut std::ffi::c_void))
        } else {
            None
        }
    }

    pub fn set_click_through(on: bool) {
        unsafe {
            if let Some(hwnd) = main_window() {
                let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let new_style = if on {
                    style | (WS_EX_TRANSPARENT.0 as isize | WS_EX_LAYERED.0 as isize)
                } else {
                    style & !(WS_EX_TRANSPARENT.0 as isize | WS_EX_LAYERED.0 as isize)
                };
                if new_style == style {
                    return;
                }
                let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_style);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOP,
                    0, 0, 0, 0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    pub fn set_taskbar_visible(visible: bool) {
        let Some(hwnd) = main_window() else {
            return;
        };
        if let Some(list) = TASKBAR_LIST.get() {
            unsafe {
                let _ = if visible {
                    list.0.AddTab(hwnd)
                } else {
                    list.0.DeleteTab(hwnd)
                };
            }
            return;
        }
        unsafe {
            // winit already initializes COM; ignore errors such as
            // RPC_E_CHANGED_MODE when it is already initialized.
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let Ok(list) = CoCreateInstance::<Option<&windows::core::IUnknown>, ITaskbarList>(
                &CLSID_TASKBAR_LIST,
                None,
                CLSCTX_ALL,
            )
            else {
                return;
            };
            if list.HrInit().is_err() {
                return;
            }
            let _ = TASKBAR_LIST.set(TaskbarListHandle(list.clone()));
            let _ = if visible {
                list.AddTab(hwnd)
            } else {
                list.DeleteTab(hwnd)
            };
        }
    }

    pub fn set_autostart(enabled: bool) {
        unsafe {
            let mut key: HKEY = mem::zeroed();
            let err = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
                0,
                KEY_SET_VALUE,
                &mut key as *mut HKEY,
            );
            if err != WIN32_ERROR(0) {
                return;
            }
            if enabled {
                let exe = std::env::current_exe().unwrap_or_default();
                if exe.as_os_str().is_empty() {
                    let _ = RegCloseKey(key);
                    return;
                }
                let wide: Vec<u16> = exe.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
                let bytes: Vec<u8> = wide.iter().flat_map(|&u| u.to_le_bytes()).collect();
                let _ = RegSetValueExW(key, w!("Gauges"), 0, REG_SZ, Some(&bytes));
            } else {
                let _ = RegDeleteValueW(key, w!("Gauges"));
            }
            let _ = RegCloseKey(key);
        }
    }

    pub fn virtual_screen_bounds() -> Option<(i32, i32, i32, i32)> {
        unsafe {
            let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if w > 0 && h > 0 {
                Some((x, y, w, h))
            } else {
                None
            }
        }
    }

    pub fn clamp_position(x: f32, y: f32, w: f32, h: f32) -> (f32, f32) {
        match virtual_screen_bounds() {
            Some((min_x, min_y, sw, sh)) => {
                let max_x = (min_x as f32 + sw as f32 - w).max(min_x as f32);
                let max_y = (min_y as f32 + sh as f32 - h).max(min_y as f32);
                (x.clamp(min_x as f32, max_x), y.clamp(min_y as f32, max_y))
            }
            None => (x, y),
        }
    }

    pub fn clamp_window_to_screen() {
        unsafe {
            let Some(hwnd) = main_window() else {
                return;
            };
            if IsIconic(hwnd).as_bool() {
                return;
            }
            let mut rect: RECT = mem::zeroed();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                if let Some((min_x, min_y, sw, sh)) = virtual_screen_bounds() {
                    let max_x = min_x + sw;
                    let max_y = min_y + sh;
                    if rect.left < min_x
                        || rect.top < min_y
                        || rect.right > max_x
                        || rect.bottom > max_y
                    {
                        let (cx, cy) = clamp_position(
                            rect.left as f32,
                            rect.top as f32,
                            (rect.right - rect.left) as f32,
                            (rect.bottom - rect.top) as f32,
                        );
                        let _ = SetWindowPos(
                            hwnd,
                            HWND(std::ptr::null_mut()),
                            cx as i32,
                            cy as i32,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
            }
        }
    }

    pub fn window_origin() -> Option<(i32, i32)> {
        unsafe {
            let hwnd = main_window()?;
            if IsIconic(hwnd).as_bool() {
                return None;
            }
            let mut rect: RECT = mem::zeroed();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                Some((rect.left, rect.top))
            } else {
                None
            }
        }
    }

    pub fn shift_window_randomly(state: &mut u64, anchor: &mut Option<(i32, i32)>) -> bool {
        fn next(state: &mut u64) -> u64 {
            if *state == 0 {
                *state = 0x9E37_79B9_7F4A_7C15;
            }
            *state ^= *state >> 12;
            *state ^= *state << 25;
            *state ^= *state >> 27;
            *state = state.wrapping_mul(0x2545_F491_4F6C_DD1D);
            *state
        }
        fn random_offset(state: &mut u64) -> i32 {
            let magnitude = 3 + (next(state) % 3) as i32;
            if next(state) & 1 == 0 {
                -magnitude
            } else {
                magnitude
            }
        }
        let dx = random_offset(state);
        let dy = random_offset(state);
        unsafe {
            let Some(hwnd) = main_window() else {
                return false;
            };
            if IsIconic(hwnd).as_bool() {
                return false;
            }
            let mut rect: RECT = mem::zeroed();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                if anchor.is_none() {
                    *anchor = Some((rect.left, rect.top));
                }
                let anchor = anchor.expect("anchor set above");
                let proposed_x = rect.left + dx;
                let proposed_y = rect.top + dy;
                let target_x = anchor.0 + (proposed_x - anchor.0).clamp(-16, 16);
                let target_y = anchor.1 + (proposed_y - anchor.1).clamp(-16, 16);
                let (cx, cy) = clamp_position(
                    target_x as f32,
                    target_y as f32,
                    (rect.right - rect.left) as f32,
                    (rect.bottom - rect.top) as f32,
                );
                return SetWindowPos(
                    hwnd,
                    HWND(std::ptr::null_mut()),
                    cx.round() as i32,
                    cy.round() as i32,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
                .is_ok();
            }
            false
        }
    }

    pub fn install_pin_hook() {
        if PIN_HOOK_INSTALLED.load(Ordering::SeqCst) {
            return;
        }
        unsafe {
            let hmod = GetModuleHandleW(None).unwrap_or_default();
            if SetWindowsHookExW(WH_MOUSE_LL, Some(pin_mouse_hook), hmod, 0).is_ok() {
                PIN_HOOK_INSTALLED.store(true, Ordering::SeqCst);
            }
        }
    }

    pub fn pin_toggle_pending() -> usize {
        PIN_TOGGLE_COUNT.swap(0, Ordering::SeqCst)
    }

    /// Pin-button hit test: `left` is the 28-unit button at x=12, y=12..40;
    /// `right` is the 28-unit button flush with the right edge, y=18..46.
    fn pin_hit(pt: POINT, rect: &RECT, fx: f32, fy: f32, left: bool) -> bool {
        let (x0, x1, y0, y1) = if left {
            (
                rect.left + (12.0 * fx) as i32,
                rect.left + (12.0 * fx) as i32 + (28.0 * fx) as i32,
                rect.top + (12.0 * fy) as i32,
                rect.top + (40.0 * fy) as i32,
            )
        } else {
            (
                rect.right - (28.0 * fx) as i32,
                rect.right,
                rect.top + (18.0 * fy) as i32,
                rect.top + (46.0 * fy) as i32,
            )
        };
        pt.x >= x0 && pt.x < x1 && pt.y >= y0 && pt.y < y1
    }

    unsafe extern "system" fn pin_mouse_hook(n_code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
        if n_code >= 0 && w_param.0 as u32 == WM_RBUTTONDOWN {
            let pt = *(l_param.0 as *const POINT);
            if let Some(hwnd) = main_window() {
                let mut rect: RECT = mem::zeroed();
                if GetWindowRect(hwnd, &mut rect).is_ok() {
                    let sx = f32::from_bits(SCALE_X.load(Ordering::SeqCst) as u32);
                    let sy = f32::from_bits(SCALE_Y.load(Ordering::SeqCst) as u32);
                    let zoom = f32::from_bits(SCALE_ZOOM.load(Ordering::SeqCst) as u32);
                    let ppp = f32::from_bits(SCALE_PPP.load(Ordering::SeqCst) as u32);
                    let fx = sx * zoom * ppp;
                    let fy = sy * zoom * ppp;
                    let in_left = pin_hit(pt, &rect, fx, fy, true);
                    let in_right = pin_hit(pt, &rect, fx, fy, false);
                    if (in_left || in_right)
                        && (unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } as i32 & 0x8000) != 0
                        && (unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } as i32 & 0x8000) != 0
                    {
                        PIN_TOGGLE_COUNT.fetch_add(1, Ordering::SeqCst);
                        unsafe { let _ = InvalidateRect(hwnd, None, false); }
                        return LRESULT(1);
                    }
                }
            }
        }
        unsafe { CallNextHookEx(HHOOK::default(), n_code, w_param, l_param) }
    }
}

#[cfg(windows)]
pub use imp::{
    clamp_window_to_screen, main_window, set_click_through, set_taskbar_visible, set_autostart,
    install_pin_hook, pin_toggle_pending, set_layout_scale, virtual_screen_bounds,
    shift_window_randomly, window_origin,
};