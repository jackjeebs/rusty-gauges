//! Tray icon + global hotkey (Windows message-pump thread).
//! Non-Windows: no-ops except `parse_combo` / `format_combo`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

static CTX: OnceLock<egui::Context> = OnceLock::new();
static HOTKEY_TOGGLE: AtomicBool = AtomicBool::new(false);
static ABOUT_REQUESTED: AtomicBool = AtomicBool::new(false);
static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);
static ALTERNATE_ENABLED: AtomicBool = AtomicBool::new(true);
static COMBO: OnceLock<Mutex<String>> = OnceLock::new();

fn combo_mutex() -> &'static Mutex<String> {
    COMBO.get_or_init(|| Mutex::new("CTRL+SHIFT+F12".to_string()))
}
static THREAD_RUNNING: AtomicBool = AtomicBool::new(false);
static ICON_VISIBLE: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
static TRAY_HWND: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static MENU_HWND: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static ICON_PRESENT: AtomicBool = AtomicBool::new(false);

fn repaint() {
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

fn current_combo() -> String {
    combo_mutex().lock().map(|g| g.clone()).unwrap_or_default()
}

pub fn set_context(ctx: egui::Context) {
    let _ = CTX.set(ctx);
}

pub fn take_hotkey_toggle() -> bool {
    HOTKEY_TOGGLE.swap(false, Ordering::SeqCst)
}



const MOD_ALT: u32 = 0x0001;
const MOD_CONTROL: u32 = 0x0002;
const MOD_SHIFT: u32 = 0x0004;
const MOD_WIN: u32 = 0x0008;

pub fn parse_combo(combo: &str) -> Option<(u32, u32)> {
    let mut flags: u32 = 0;
    let mut key: Option<u32> = None;
    for raw in combo.split('+') {
        let token = raw.trim().to_ascii_uppercase();
        if token.is_empty() {
            return None;
        }
        match token.as_str() {
            "CTRL" | "CONTROL" => flags |= MOD_CONTROL,
            "ALT" => flags |= MOD_ALT,
            "SHIFT" => flags |= MOD_SHIFT,
            "WIN" | "SUPER" => flags |= MOD_WIN,
            _ => {
                // F-key only when the remainder parses as 1..=24; bare
                // "F" (format_combo for Key::F) falls through to single-char.
                let fkey = token
                    .strip_prefix('F')
                    .and_then(|rest| rest.parse::<u32>().ok())
                    .filter(|n| (1..=24).contains(n));
                let vk = if let Some(n) = fkey {
                    0x70 + n - 1
                } else if token.len() == 1 {
                    let c = token.as_bytes()[0];
                    if c.is_ascii_uppercase() {
                        0x41 + (c - b'A') as u32
                    } else if c.is_ascii_digit() {
                        0x30 + (c - b'0') as u32
                    } else {
                        return None;
                    }
                } else {
                    match token.as_str() {
                        "SPACE" => 0x20,
                        "TAB" => 0x09,
                        "ENTER" | "RETURN" => 0x0D,
                        "ESCAPE" => 0x1B,
                        "BACKSPACE" => 0x08,
                        "DELETE" => 0x2E,
                        "HOME" => 0x24,
                        "END" => 0x23,
                        "PAGEUP" => 0x21,
                        "PAGEDOWN" => 0x22,
                        "UP" => 0x26,
                        "DOWN" => 0x28,
                        "LEFT" => 0x25,
                        "RIGHT" => 0x27,
                        "MINUS" => 0xBD,
                        "EQUAL" => 0xBB,
                        "COMMA" => 0xBC,
                        "PERIOD" => 0xBE,
                        "SLASH" => 0xBF,
                        "SEMICOLON" => 0xBA,
                        "APOSTROPHE" => 0xDE,
                        "LBRACKET" => 0xDB,
                        "RBRACKET" => 0xDD,
                        "BACKSLASH" => 0xDC,
                        _ => return None,
                    }
                };
                if key.is_some() {
                    return None;
                }
                key = Some(vk);
            }
        }
    }
    Some((flags, key?))
}

/// egui 0.31 has no modifier `Key` variants (and no WIN flag in
/// `Modifiers` on Windows), so modifiers come from the event's
/// `Modifiers` snapshot and `keys` must contain exactly one key.
pub fn format_combo(modifiers: egui::Modifiers, keys: &[egui::Key]) -> Option<String> {
    if keys.len() != 1 {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if modifiers.ctrl {
        parts.push("CTRL");
    }
    if modifiers.alt {
        parts.push("ALT");
    }
    if modifiers.shift {
        parts.push("SHIFT");
    }
    if modifiers.mac_cmd {
        parts.push("WIN");
    }
    parts.push(key_name(*keys.first()?)?);
    Some(parts.join("+"))
}

fn key_name(key: egui::Key) -> Option<&'static str> {
    use egui::Key::*;
    Some(match key {
        F1 => "F1",
        F2 => "F2",
        F3 => "F3",
        F4 => "F4",
        F5 => "F5",
        F6 => "F6",
        F7 => "F7",
        F8 => "F8",
        F9 => "F9",
        F10 => "F10",
        F11 => "F11",
        F12 => "F12",
        F13 => "F13",
        F14 => "F14",
        F15 => "F15",
        F16 => "F16",
        F17 => "F17",
        F18 => "F18",
        F19 => "F19",
        F20 => "F20",
        F21 => "F21",
        F22 => "F22",
        F23 => "F23",
        F24 => "F24",
        A => "A",
        B => "B",
        C => "C",
        D => "D",
        E => "E",
        F => "F",
        G => "G",
        H => "H",
        I => "I",
        J => "J",
        K => "K",
        L => "L",
        M => "M",
        N => "N",
        O => "O",
        P => "P",
        Q => "Q",
        R => "R",
        S => "S",
        T => "T",
        U => "U",
        V => "V",
        W => "W",
        X => "X",
        Y => "Y",
        Z => "Z",
        Num0 => "0",
        Num1 => "1",
        Num2 => "2",
        Num3 => "3",
        Num4 => "4",
        Num5 => "5",
        Num6 => "6",
        Num7 => "7",
        Num8 => "8",
        Num9 => "9",
        Space => "SPACE",
        Tab => "TAB",
        Enter => "ENTER",
        Escape => "ESCAPE",
        Backspace => "BACKSPACE",
        Delete => "DELETE",
        Home => "HOME",
        End => "END",
        PageUp => "PAGEUP",
        PageDown => "PAGEDOWN",
        ArrowUp => "UP",
        ArrowDown => "DOWN",
        ArrowLeft => "LEFT",
        ArrowRight => "RIGHT",
        Minus => "MINUS",
        Equals => "EQUAL",
        Comma => "COMMA",
        Period => "PERIOD",
        Slash => "SLASH",
        Semicolon => "SEMICOLON",
        Quote => "APOSTROPHE",
        OpenBracket => "LBRACKET",
        CloseBracket => "RBRACKET",
        Backslash => "BACKSLASH",
        _ => return None,
    })
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::Win32::Foundation::{HWND, HINSTANCE, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey};
    use windows::Win32::UI::Shell::{
        NOTIFYICONDATAW, NIM_ADD, NIM_DELETE, NIF_ICON, NIF_MESSAGE, NIF_TIP, Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW};
    use windows::core::{PCWSTR, w};

    unsafe fn toggle_main_window() {
        if let Some(hwnd) = crate::overlay::main_window() {
            if IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_HIDE);
            } else if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    pub fn take_about_request() -> bool {
        ABOUT_REQUESTED.swap(false, Ordering::SeqCst)
    }

    pub fn take_exit_request() -> bool {
        EXIT_REQUESTED.swap(false, Ordering::SeqCst)
    }

    pub fn init(tray_icon_enabled: bool, alternate_enabled: bool, combo: &str) {
        ALTERNATE_ENABLED.store(alternate_enabled, Ordering::SeqCst);
        if let Ok(mut g) = combo_mutex().lock() {
            *g = combo.to_string();
        }
        ICON_VISIBLE.store(tray_icon_enabled, Ordering::SeqCst);
        if THREAD_RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(tray_thread);
    }

    pub fn update_hotkey(enabled: bool, combo: &str) {
        ALTERNATE_ENABLED.store(enabled, Ordering::SeqCst);
        if let Ok(mut g) = combo_mutex().lock() {
            *g = combo.to_string();
        }
        let hwnd_usize = TRAY_HWND.load(Ordering::SeqCst);
        if hwnd_usize != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_usize as *mut _),
                    WM_APP + 1,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn set_icon_visible(visible: bool) {
        ICON_VISIBLE.store(visible, Ordering::SeqCst);
        let hwnd_usize = TRAY_HWND.load(Ordering::SeqCst);
        if hwnd_usize != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_usize as *mut _),
                    if visible { WM_APP + 2 } else { WM_APP + 3 },
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn stop() {
        let hwnd_usize = TRAY_HWND.load(Ordering::SeqCst);
        if hwnd_usize != 0 {
            // Post to the tray thread's queue (not the caller's), so its
            // GetMessageW loop returns 0 and the cleanup after the loop runs.
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_usize as *mut _),
                    WM_QUIT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    unsafe fn register_current_hotkey(hwnd: HWND) {
        let _ = UnregisterHotKey(hwnd, 1);
        if ALTERNATE_ENABLED.load(Ordering::SeqCst) {
            if let Some((flags, vk)) = parse_combo(&current_combo()) {
                if RegisterHotKey(hwnd, 1, HOT_KEY_MODIFIERS(flags), vk).is_err() {
                    eprintln!("RegisterHotKey failed for combo {}", current_combo());
                }
            }
        }
    }

    unsafe fn add_icon(hwnd: HWND) {
        if ICON_PRESENT.swap(true, Ordering::SeqCst) {
            return;
        }
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let hicon = LoadImageW(
            hinstance,
            PCWSTR(1usize as *const u16),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        )
        .map(|h| HICON(h.0))
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or_default();
        let mut data: NOTIFYICONDATAW = std::mem::zeroed();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = WM_USER + 1;
        data.hIcon = hicon;
        let tip: Vec<u16> = "Rusty Gauges"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        data.szTip[..tip.len()].copy_from_slice(&tip);
        if Shell_NotifyIconW(NIM_ADD, &data).as_bool() == false {
            ICON_PRESENT.store(false, Ordering::SeqCst);
        }
    }

    unsafe fn delete_icon(hwnd: HWND) {
        if !ICON_PRESENT.swap(false, Ordering::SeqCst) {
            return;
        }
        let mut data: NOTIFYICONDATAW = std::mem::zeroed();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    }

    unsafe fn show_context_menu(hwnd: HWND) {
        let owner_usize = MENU_HWND.load(Ordering::SeqCst);
        let owner = if owner_usize != 0 { HWND(owner_usize as *mut _) } else { hwnd };
        let menu = match CreatePopupMenu() {
            Ok(m) => m,
            Err(_) => return,
        };
        let _ = AppendMenuW(menu, MF_STRING, 1001, w!("About..."));
        let _ = AppendMenuW(menu, MF_STRING, 1002, w!("Exit"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(owner);
        let _ = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            0,
            owner,
            None,
        );
        let _ = PostMessageW(owner, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_HOTKEY if wparam.0 == 1 => {
                HOTKEY_TOGGLE.store(true, Ordering::SeqCst);
                repaint();
                LRESULT(0)
            }
            msg if msg == WM_USER + 1 => {
                match lparam.0 as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        toggle_main_window();
                        repaint();
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        show_context_menu(hwnd);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_COMMAND if wparam.0 == 1001 => {
                ABOUT_REQUESTED.store(true, Ordering::SeqCst);
                repaint();
                LRESULT(0)
            }
            WM_COMMAND if wparam.0 == 1002 => {
                EXIT_REQUESTED.store(true, Ordering::SeqCst);
                repaint();
                LRESULT(0)
            }
            msg if msg == WM_APP + 1 => {
                register_current_hotkey(hwnd);
                LRESULT(0)
            }
            msg if msg == WM_APP + 2 => {
                add_icon(hwnd);
                LRESULT(0)
            }
            msg if msg == WM_APP + 3 => {
                delete_icon(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                delete_icon(hwnd);
                let _ = UnregisterHotKey(hwnd, 1);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn tray_thread() {
        unsafe {
            let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class_name = w!("RustyGaugesTray");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance,
                lpszClassName: class_name,
                ..std::mem::zeroed()
            };
            if RegisterClassW(&wc) == 0 {
                THREAD_RUNNING.store(false, Ordering::SeqCst);
                return;
            }
            let hwnd = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                HMENU(std::ptr::null_mut()),
                hinstance,
                None,
            ) {
                Ok(h) => h,
                Err(_) => {
                    let _ = UnregisterClassW(class_name, hinstance);
                    THREAD_RUNNING.store(false, Ordering::SeqCst);
                    return;
                }
            };
            TRAY_HWND.store(hwnd.0 as usize, Ordering::SeqCst);
            let menu_hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                PCWSTR::null(),
                WS_POPUP,
                0, 0, 0, 0,
                HWND(std::ptr::null_mut()),
                HMENU(std::ptr::null_mut()),
                hinstance,
                None,
            );
            if let Ok(m) = menu_hwnd {
                let _ = ShowWindow(m, SW_HIDE);
                MENU_HWND.store(m.0 as usize, Ordering::SeqCst);
            }
            register_current_hotkey(hwnd);
            if ICON_VISIBLE.load(Ordering::SeqCst) {
                add_icon(hwnd);
            }
            let mut msg = MSG::default();
            loop {
                let ret = GetMessageW(&mut msg, HWND(std::ptr::null_mut()), 0, 0);
                if ret.0 == 0 || ret.0 == -1 {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // Loop exit (WM_QUIT via stop(), or WM_DESTROY above).
            delete_icon(hwnd);
            let _ = UnregisterHotKey(hwnd, 1);
            let _ = DestroyWindow(hwnd);
            let menu_hwnd_usize = MENU_HWND.load(Ordering::SeqCst);
            if menu_hwnd_usize != 0 {
                let _ = DestroyWindow(HWND(menu_hwnd_usize as *mut _));
                MENU_HWND.store(0, Ordering::SeqCst);
            }
            TRAY_HWND.store(0, Ordering::SeqCst);
            let _ = UnregisterClassW(class_name, hinstance);
            THREAD_RUNNING.store(false, Ordering::SeqCst);
        }
    }
}

#[cfg(windows)]
pub use imp::{init, set_icon_visible, stop, take_about_request, take_exit_request, update_hotkey};

#[cfg(not(windows))]
pub fn init(_tray_icon_enabled: bool, _alternate_enabled: bool, _combo: &str) {}
#[cfg(not(windows))]
pub fn update_hotkey(_enabled: bool, _combo: &str) {}
#[cfg(not(windows))]
pub fn set_icon_visible(_visible: bool) {}
#[cfg(not(windows))]
pub fn stop() {}
#[cfg(not(windows))]
pub fn take_about_request() -> bool {
    false
}
#[cfg(not(windows))]
pub fn take_exit_request() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ctrl_shift_f12() {
        assert_eq!(parse_combo("CTRL+SHIFT+F12"), Some((0x0006, 0x7B)));
    }

    #[test]
    fn parse_case_and_order_insensitive() {
        assert_eq!(parse_combo("shift+ctrl+f12"), Some((0x0006, 0x7B)));
    }

    #[test]
    fn parse_unknown_key() {
        assert_eq!(parse_combo("CTRL+SHIFT+NOPE"), None);
        assert_eq!(parse_combo("CTRL"), None);
        assert_eq!(parse_combo("CTRL+F12+F13"), None);
    }

    #[test]
    fn format_ctrl_shift_f12() {
        let modifiers = egui::Modifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            format_combo(modifiers, &[egui::Key::F12]),
            Some("CTRL+SHIFT+F12".to_string())
        );
        assert_eq!(format_combo(Default::default(), &[]), None);
    }
}
