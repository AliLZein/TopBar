use std::{ptr::{null, null_mut}, sync::OnceLock};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use windows::Win32::{Media::Audio::{Endpoints::IAudioEndpointVolume, *}, System::Com::*};
use windows_sys::Win32::{Foundation::*, System::LibraryLoader::GetModuleHandleW, UI::Input::KeyboardAndMouse::*, UI::Shell::*, UI::WindowsAndMessaging::*};

fn endpoint() -> Option<IAudioEndpointVolume> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        all.GetDefaultAudioEndpoint(eRender, eConsole).ok()?.Activate(CLSCTX_ALL, None).ok()
    }
}
pub fn volume() -> f32 {
    endpoint().and_then(|e| unsafe { e.GetMasterVolumeLevelScalar().ok() }).unwrap_or(0.0)
}
pub fn set_volume(level: f32) {
    if let Some(e) = endpoint() {
        unsafe { let _ = e.SetMasterVolumeLevelScalar(level, std::ptr::null()); }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Returns the taskbar's setting from before we touched it.
pub fn taskbar_state() -> u32 {
    unsafe {
        let mut data: APPBARDATA = std::mem::zeroed();
        data.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
        SHAppBarMessage(ABM_GETSTATE, &mut data) as u32
    }
}
pub fn taskbar_setting(state: u32) {
    unsafe {
        let mut data: APPBARDATA = std::mem::zeroed();
        data.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
        data.lParam = state as _;
        SHAppBarMessage(ABM_SETSTATE, &mut data);
    }
}
pub fn show_taskbar(show: bool) {
    for class in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
        unsafe {
            let bar = FindWindowW(wide(class).as_ptr(), null());
            if !bar.is_null() && (IsWindowVisible(bar) != 0) != show {
                ShowWindow(bar, if show { SW_SHOW } else { SW_HIDE });
            }
        }
    }
}
pub fn find(title: &str) -> HWND {
    unsafe { FindWindowW(null(), wide(title).as_ptr()) }
}

static ON_WIN: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static ON_FILE_KEY: OnceLock<Box<dyn Fn(isize, bool) + Send + Sync>> = OnceLock::new();
static ON_CLOSE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static SHOWING: AtomicBool = AtomicBool::new(false);

pub fn set_showing(on: bool) {
    SHOWING.store(on, SeqCst);
}
static HELD: AtomicBool = AtomicBool::new(false);
static COMBO: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    let key = &*(data as *const KBDLLHOOKSTRUCT);
    if code >= 0 && key.flags & LLKHF_INJECTED == 0 {
        let down = message as u32 == WM_KEYDOWN || message as u32 == WM_SYSKEYDOWN;
        if key.vkCode == VK_LWIN as u32 || key.vkCode == VK_RWIN as u32 {
            if down && !HELD.swap(true, SeqCst) {
                COMBO.store(false, SeqCst);
                // An unused key, so Windows doesn't open its own Start menu
                keybd_event(0xE8, 0, 0, 0);
                keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
            } else if !down {
                HELD.store(false, SeqCst);
                if !COMBO.load(SeqCst) {
                    if let Some(open) = ON_WIN.get() {
                        open();
                    }
                }
            }
        } else if down && SHOWING.load(SeqCst) && (key.vkCode == VK_ESCAPE as u32 || key.vkCode == VK_SPACE as u32) {
            if let Some(close) = ON_CLOSE.get() {
                SHOWING.store(false, SeqCst);
                close();
                return 1;
            }
        } else if down && !HELD.load(SeqCst) && (key.vkCode == VK_SPACE as u32 || key.vkCode == 'F' as u32)
            && GetAsyncKeyState(VK_CONTROL as i32) >= 0 && GetAsyncKeyState(VK_MENU as i32) >= 0
        {
            if let (Some(window), Some(act)) = (file_list(), ON_FILE_KEY.get()) {
                act(window, key.vkCode == 'F' as u32);
                return 1;
            }
        } else if down {
            COMBO.store(true, SeqCst);
        }
    }
    CallNextHookEx(null_mut(), code, message, data)
}

/// The Explorer window, but only while its file list has the keyboard (not while typing a name).
unsafe fn file_list() -> Option<isize> {
    let class = |window: HWND| {
        let mut name = [0u16; 64];
        let n = GetClassNameW(window, name.as_mut_ptr(), 64);
        String::from_utf16_lossy(&name[..n.max(0) as usize])
    };
    let front = GetForegroundWindow();
    if class(front) != "CabinetWClass" {
        return None;
    }
    let mut info: GUITHREADINFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    GetGUIThreadInfo(GetWindowThreadProcessId(front, std::ptr::null_mut()), &mut info);
    (class(info.hwndFocus) == "DirectUIHWND").then_some(front as isize)
}

/// (left mouse button down, Ctrl down)
pub fn held() -> (bool, bool) {
    unsafe { (GetAsyncKeyState(VK_LBUTTON as i32) < 0, GetAsyncKeyState(VK_CONTROL as i32) < 0) }
}
/// The Explorer window, if its file list is in use.
pub fn explorer() -> Option<isize> {
    unsafe { file_list() }
}
pub fn on_file_key(action: impl Fn(isize, bool) + Send + Sync + 'static) {
    let _ = ON_FILE_KEY.set(Box::new(action));
}
pub fn on_close_key(action: impl Fn() + Send + Sync + 'static) {
    let _ = ON_CLOSE.set(Box::new(action));
}

/// Runs `action` when the Windows key is tapped on its own.
pub fn on_windows_key(action: impl Fn() + Send + Sync + 'static) {
    let _ = ON_WIN.set(Box::new(action));
    unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), GetModuleHandleW(null()), 0) };
}
