use std::mem;
use windows_sys::core::BOOL;
use windows_sys::Win32::{Foundation::*, Graphics::Dwm::*, System::Threading::*, UI::WindowsAndMessaging::*};

pub type Window = HWND;

fn process_id(window: HWND) -> u32 {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(window, &mut id) };
    id
}

pub fn process_name(id: u32) -> String {
    let path = path_of(id).unwrap_or_default();
    let name = std::path::Path::new(&path).file_stem().map(|n| n.to_string_lossy().into_owned());
    name.unwrap_or_else(|| "System sounds".into())
}

fn exe_path(window: HWND) -> Option<String> {
    path_of(process_id(window))
}

fn path_of(id: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

unsafe extern "system" fn collect(window: HWND, data: LPARAM) -> BOOL {
    let list = &mut *(data as *mut Vec<(String, HWND)>);
    let mut cloaked = 0u32;
    DwmGetWindowAttribute(window, DWMWA_CLOAKED as _, &mut cloaked as *mut _ as _, 4);
    let tool = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0;
    if IsWindowVisible(window) != 0
        && cloaked == 0
        && !tool
        && GetWindow(window, GW_OWNER).is_null()
        && GetWindowTextLengthW(window) > 0
        && process_id(window) != std::process::id()
    {
        if let Some(path) = exe_path(window) {
            if !path.ends_with("ApplicationFrameHost.exe") && !list.iter().any(|(p, _)| *p == path) {
                list.push((path, window));
            }
        }
    }
    1
}

/// One window per running program, in a stable order.
pub fn running() -> Vec<(String, HWND)> {
    let mut list: Vec<(String, HWND)> = Vec::new();
    unsafe { EnumWindows(Some(collect), &mut list as *mut _ as LPARAM) };
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list
}

pub fn focus(window: HWND) {
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
    }
}

pub fn close(window: HWND) {
    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
}

/// Path of the program in front, unless it's this one.
pub fn active_path() -> Option<String> {
    let window = unsafe { GetForegroundWindow() };
    if process_id(window) == std::process::id() {
        return None;
    }
    exe_path(window)
}

pub fn cursor() -> (i32, i32) {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    (p.x, p.y)
}

pub fn screen_height() -> i32 {
    unsafe { GetSystemMetrics(SM_CYSCREEN) }
}

/// Title of the active window and whether it covers the screen. None if it is one of ours.
pub fn foreground() -> Option<(String, Option<bool>)> {
    // Things happening on another monitor leave the bar as it was
    let primary = |x: i32, y: i32| unsafe { x >= 0 && y >= 0 && x < GetSystemMetrics(SM_CXSCREEN) && y < screen_height() };
    unsafe {
        let window = GetForegroundWindow();
        if process_id(window) == std::process::id() {
            return None;
        }
        let mut class = [0u16; 32];
        let n = GetClassNameW(window, class.as_mut_ptr(), 32);
        let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
        if class == "Progman" || class == "WorkerW" {
            let (x, y) = cursor();
            return Some(("Desktop".into(), primary(x, y).then_some(false)));
        }
        let mut r: RECT = mem::zeroed();
        GetWindowRect(window, &mut r);
        let fullscreen = r.left <= 0 && r.top <= 0 && r.right >= GetSystemMetrics(SM_CXSCREEN) && r.bottom >= screen_height();
        let here = primary((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        Some((crate::win::active_title(), here.then(|| IsZoomed(window) != 0 || fullscreen)))
    }
}
