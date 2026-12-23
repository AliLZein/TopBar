use std::{mem, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::RECT,
    Globalization::*,
    Graphics::Gdi::*,
    System::Power::*,
    UI::Controls::*,
    UI::Input::KeyboardAndMouse::*,
    UI::Shell::*,
    UI::WindowsAndMessaging::*,
};

/// Screen width, and the bottom of the area above the Windows taskbar.
pub fn screen() -> (i32, i32) {
    unsafe {
        let mut r: RECT = mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut _ as _, 0);
        (GetSystemMetrics(SM_CXSCREEN), r.bottom)
    }
}

pub fn active_title() -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(GetForegroundWindow(), buf.as_mut_ptr(), 256) };
    let title = String::from_utf16_lossy(&buf[..len.max(0) as usize]);
    if title.chars().count() > 48 {
        title.chars().take(47).chain(Some('…')).collect()
    } else {
        title
    }
}

/// The keyboard language, such as ENG - US.
pub fn language() -> String {
    unsafe {
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), null_mut());
        let locale = GetKeyboardLayout(thread) as usize as u32 & 0xFFFF;
        let read = |what| {
            let mut buf = [0u16; 9];
            let n = GetLocaleInfoW(locale, what, buf.as_mut_ptr(), 9);
            if n <= 1 {
                return String::new();
            }
            String::from_utf16_lossy(&buf[..(n as usize - 1)]).to_uppercase()
        };
        format!(
            "{} - {}",
            read(LOCALE_SISO639LANGNAME2),
            read(LOCALE_SISO3166CTRYNAME)
        )
    }
}

fn power() -> SYSTEM_POWER_STATUS {
    unsafe {
        let mut status: SYSTEM_POWER_STATUS = mem::zeroed();
        GetSystemPowerStatus(&mut status);
        status
    }
}

pub fn charging() -> bool {
    power().ACLineStatus == 1
}

pub fn battery_icon() -> String {
    let percent: u32 = battery().trim_end_matches('%').parse().unwrap_or(100);
    // Plugged in shows the bolt versions, on battery the plain ones
    let code = match (charging(), percent >= 95) {
        (true, true) => 0xEA93,
        (true, false) => 0xE85A + percent / 10,
        (false, true) => 0xE83F,
        (false, false) => 0xE850 + percent / 10,
    };
    char::from_u32(code).unwrap_or(' ').to_string()
}

pub fn battery() -> String {
    unsafe {
        let mut status: SYSTEM_POWER_STATUS = mem::zeroed();
        if GetSystemPowerStatus(&mut status) == 0 || status.BatteryLifePercent > 100 {
            return String::new();
        }
        format!("{}%", status.BatteryLifePercent)
    }
}

/// Reads a program's own 64px icon (cached by path).
pub fn icon(path: &str) -> Option<slint::Image> {
    thread_local! {
        static APP_ICONS: std::cell::RefCell<std::collections::HashMap<String, Option<slint::Image>>> =
            Default::default();
    }
    APP_ICONS.with_borrow_mut(|cache| {
        cache
            .entry(path.to_string())
            .or_insert_with(|| {
                let name = wide_path(path);
                unsafe {
                    let mut handle: HICON = null_mut();
                    PrivateExtractIconsW(name.as_ptr(), 0, 64, 64, &mut handle, null_mut(), 1, 0);
                    pixels(handle, 64)
                }
            })
            .clone()
    })
}

/// The icon Windows shows for a shortcut.
pub fn file_icon(path: &str) -> Option<slint::Image> {
    thread_local! {
        static SEEN: std::cell::RefCell<std::collections::HashMap<String, Option<slint::Image>>> =
            Default::default();
    }
    SEEN.with_borrow_mut(|seen| {
        seen.entry(path.to_string())
            .or_insert_with(|| load_file_icon(path))
            .clone()
    })
}

fn load_file_icon(path: &str) -> Option<slint::Image> {
    let name = wide_path(path);
    unsafe {
        let mut info: SHFILEINFOW = mem::zeroed();
        // Taking it from the system image list leaves off the shortcut arrow
        let list = SHGetFileInfoW(
            name.as_ptr(),
            0,
            &mut info,
            mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_LARGEICON,
        );
        if list == 0 {
            return None;
        }
        pixels(ImageList_GetIcon(list as _, info.iIcon, ILD_TRANSPARENT), 32)
    }
}

pub fn key(code: u8) {
    unsafe {
        keybd_event(code, 0, 0, 0);
        keybd_event(code, 0, KEYEVENTF_KEYUP, 0);
    }
}

pub fn open(path: &str) {
    let verb: [u16; 5] = [111, 112, 101, 110, 0]; // "open"
    unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            path.encode_utf16()
                .chain(Some(0))
                .collect::<Vec<u16>>()
                .as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
}

fn wide_path(path: &str) -> [u16; 260] {
    let mut name = [0u16; 260];
    for (slot, c) in name.iter_mut().zip(path.encode_utf16().take(259)) {
        *slot = c;
    }
    name
}

#[allow(non_snake_case)]
fn pixels(handle: HICON, SIZE: i32) -> Option<slint::Image> {
    unsafe {
        if handle.is_null() {
            return None;
        }
        let mut info: ICONINFO = mem::zeroed();
        if GetIconInfo(handle, &mut info) == 0 {
            DestroyIcon(handle);
            return None;
        }
        let mut bmi: BITMAPINFO = mem::zeroed();
        bmi.bmiHeader.biSize = mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = SIZE;
        bmi.bmiHeader.biHeight = -SIZE; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
        let dc = GetDC(null_mut());
        let lines = GetDIBits(
            dc,
            info.hbmColor,
            0,
            SIZE as u32,
            pixels.as_mut_ptr() as _,
            &mut bmi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(null_mut(), dc);
        DeleteObject(info.hbmColor);
        DeleteObject(info.hbmMask);
        DestroyIcon(handle);
        if lines == 0 {
            return None;
        }
        let opaque = pixels.chunks(4).all(|p| p[3] == 0);
        for p in pixels.chunks_mut(4) {
            p.swap(0, 2); // BGRA to RGBA
            if opaque {
                p[3] = 255;
            }
        }
        let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
            &pixels,
            SIZE as u32,
            SIZE as u32,
        );
        Some(slint::Image::from_rgba8(buffer))
    }
}

unsafe extern "system" fn found(
    monitor: HMONITOR,
    _: HDC,
    _: *mut windows_sys::Win32::Foundation::RECT,
    list: isize,
) -> i32 {
    let mut info: MONITORINFO = mem::zeroed();
    info.cbSize = mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(monitor, &mut info) != 0 {
        let r = info.rcMonitor;
        if r.left != 0 || r.top != 0 {
            (*(list as *mut Vec<(i32, i32)>)).push(((r.left + r.right) / 2, (r.top + r.bottom) / 2));
        }
    }
    1
}

/// The centre of every monitor except the main one.
pub fn other_monitors() -> Vec<(i32, i32)> {
    let mut list: Vec<(i32, i32)> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            std::ptr::null(),
            Some(found),
            &mut list as *mut _ as isize,
        )
    };
    list
}

/// (left, top, width, height, work-area bottom) of the monitor holding this point.
pub fn monitor_at((x, y): (i32, i32)) -> (i32, i32, i32, i32, i32) {
    unsafe {
        let at = windows_sys::Win32::Foundation::POINT { x, y };
        let mut info: MONITORINFO = mem::zeroed();
        info.cbSize = mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut info);
        let r = info.rcMonitor;
        (r.left, r.top, r.right - r.left, r.bottom - r.top, info.rcWork.bottom)
    }
}

/// The main monitor, where the main drop-down and dock live.
pub fn monitor() -> (i32, i32, i32, i32, i32) {
    monitor_at((0, 0))
}
