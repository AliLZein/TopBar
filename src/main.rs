#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod apps;
mod calendar;
mod desktop;
mod launcher;
mod media;
mod mixer;
mod notices;
mod office;
mod panel;
mod pins;
mod preview;
mod screens;
mod system;
mod win;
use chrono::Local;
use slint::{ComponentHandle, ModelRc, PhysicalPosition, PhysicalSize, Timer, TimerMode, VecModel};
use std::{cell::RefCell, collections::HashMap, path::Path, rc::Rc, time::Duration};

slint::include_modules!();

// Used when there is no dock.txt. Missing apps are skipped.
const DEFAULT_APPS: &str = r"C:\Windows\explorer.exe
C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe
C:\Program Files\Mozilla Firefox\firefox.exe
C:\Users\%USERNAME%\AppData\Local\Programs\Microsoft VS Code\Code.exe
C:\Program Files (x86)\Steam\steam.exe
C:\Program Files\Notepad++\notepad++.exe
C:\Windows\System32\cmd.exe";

fn flash_status(weak: slint::Weak<Island>, text: &str, busy: bool, clear_ms: u64) {
    if let Some(island) = weak.upgrade() {
        island.set_status_text(text.into());
        island.set_busy(busy);
    }
    if clear_ms > 0 {
        let later = weak.clone();
        Timer::single_shot(Duration::from_millis(clear_ms), move || {
            if let Some(island) = later.upgrade() {
                island.set_busy(false);
                island.set_status_text("".into());
            }
        });
    }
}

mod audio_switch {
    use std::collections::HashMap;
    use std::os::windows::process::CommandExt;
    use windows::{
        core::{Interface, GUID, HRESULT, PCWSTR, PWSTR},
        Win32::{
            Media::Audio::{
                eCapture, eCommunications, eConsole, eMultimedia, eRender,
                IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
            },
            System::Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL,
                COINIT_MULTITHREADED,
            },
        },
    };

    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

    #[repr(C)]
    struct IPolicyConfigVtbl {
        // IUnknown
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
        // IPolicyConfig (slots 3..=12)
        get_mix_format: usize,
        get_device_format: usize,
        reset_device_format: usize,
        set_device_format: usize,
        get_processing_period: usize,
        set_processing_period: usize,
        get_share_mode: usize,
        set_share_mode: usize,
        get_property_value: usize,
        set_property_value: usize,
        set_default_endpoint: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, i32) -> HRESULT,
        set_endpoint_visibility: usize,
    }

    pub struct AudioDevice {
        pub id: String,
        pub name: String,
        pub is_default: bool,
    }

    fn friendly_names_map() -> HashMap<String, String> {
        let script = r#"
Get-PnpDevice -Class AudioEndpoint -Status OK | ForEach-Object {
    "$($_.InstanceId)|$($_.FriendlyName)"
}
"#;
        let raw = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", script])
            .creation_flags(0x0800_0000)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();

        let mut map = HashMap::new();
        for line in raw.lines() {
            if let Some((inst, name)) = line.split_once('|') {
                if let Some(start) = inst.rfind('{') {
                    let guid = inst[start..].trim().to_lowercase();
                    map.insert(guid, name.trim().to_string());
                }
            }
        }
        map
    }

    fn enum_flow(
        enumerator: &IMMDeviceEnumerator,
        flow: windows::Win32::Media::Audio::EDataFlow,
        names: &HashMap<String, String>,
    ) -> Vec<AudioDevice> {
        let mut out = Vec::new();
        unsafe {
            let default_id = enumerator
                .GetDefaultAudioEndpoint(flow, eConsole)
                .ok()
                .and_then(|d| d.GetId().ok())
                .map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as _));
                    s
                })
                .unwrap_or_default();

            let Ok(collection) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
                return out;
            };
            let count = collection.GetCount().unwrap_or(0);
            for i in 0..count {
                let Ok(dev) = collection.Item(i) else { continue };
                let Ok(id_ptr) = dev.GetId() else { continue };
                let id = id_ptr.to_string().unwrap_or_default();
                CoTaskMemFree(Some(id_ptr.0 as _));

                let guid = id
                    .rfind('{')
                    .map(|s| id[s..].to_lowercase())
                    .unwrap_or_default();
                let name = names
                    .get(&guid)
                    .cloned()
                    .unwrap_or_else(|| id.clone());
                let is_default = !default_id.is_empty() && id == default_id;
                out.push(AudioDevice { id, name, is_default });
            }
        }
        out
    }

    pub fn list_devices() -> (Vec<AudioDevice>, Vec<AudioDevice>) {
        let names = friendly_names_map();
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return (Vec::new(), Vec::new());
            };
            (
                enum_flow(&enumerator, eRender, &names),
                enum_flow(&enumerator, eCapture, &names),
            )
        }
    }

    pub fn set_default_by_name(is_output: bool, target_name: &str) -> bool {
        let (outs, ins) = list_devices();
        let list = if is_output { outs } else { ins };
        let Some(dev) = list.into_iter().find(|d| d.name == target_name) else {
            return false;
        };
        set_default_by_id(&dev.id)
    }

    pub fn set_default_by_id(id: &str) -> bool {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
            let mut raw_ptr: *mut core::ffi::c_void = std::ptr::null_mut();

            let hr = windows::Win32::System::Com::CoCreateInstance(
                &CLSID_POLICY_CONFIG,
                None,
                CLSCTX_ALL,
            )
            .and_then(|unk: windows::core::IUnknown| {
                let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
                let res = (unk.vtable().QueryInterface)(
                    unk.as_raw(),
                    &IID_IPOLICY_CONFIG,
                    &mut p,
                );
                if res.is_ok() {
                    raw_ptr = p;
                    Ok(())
                } else {
                    Err(res.into())
                }
            });

            if hr.is_err() || raw_ptr.is_null() {
                return false;
            }

            let vtbl = &*(*(raw_ptr as *const *const IPolicyConfigVtbl));
            let mut ok = true;
            for role in [eConsole.0, eMultimedia.0, eCommunications.0] {
                if (vtbl.set_default_endpoint)(raw_ptr, PCWSTR(wide.as_ptr()), role).is_err() {
                    ok = false;
                }
            }
            (vtbl.release)(raw_ptr);
            let _ = PWSTR::null();
            ok
        }
    }
}

fn list_audio_devices() -> (Vec<Row>, Vec<Row>) {
    let (outs, ins) = audio_switch::list_devices();
    let map = |list: Vec<audio_switch::AudioDevice>, detail: &str| {
        list.into_iter()
            .map(|d| Row {
                name: d.name.into(),
                detail: if d.is_default {
                    format!("{detail} (Active)").into()
                } else {
                    detail.into()
                },
                connected: d.is_default,
                secure: false,
            })
            .collect()
    };
    (map(outs, "Output"), map(ins, "Input"))
}

fn main() -> Result<(), slint::PlatformError> {
    std::env::set_var("WGPU_BACKEND", "dx12");
    std::env::set_var("SLINT_BACKEND", "winit-femtovg-wgpu");
    apps::watch();
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "User".into());
    let bar = Bar::new()?;
    let dock = Dock::new()?;
    bar.set_user(user.into());
    let awake = std::cell::Cell::new(false);
    let weak = bar.as_weak();
    bar.on_status(move |i| match i {
        1 => win::key(0xAD),
        20 | 30 | 99 => {
            if let Some(bar) = weak.upgrade() {
                match i {
                    20 => bar.invoke_menu(),
                    30 => bar.invoke_calendar(),
                    _ => bar.invoke_quit(),
                }
            }
        }
        13 => desktop::keys(&[0x5B, 0x56]),
        14 => {
            awake.set(!awake.get());
            desktop::keep_awake(awake.get());
            if let Some(bar) = weak.upgrade() {
                bar.set_awake(awake.get());
            }
        }
        0 => win::open("ms-actioncenter:controlcenter/bluetooth"),
        10 => win::open("ms-screenclip:"),
        2 => win::open("ms-availablenetworks:"),
        6 => win::key(0xB1),
        7 => win::key(0xB3),
        8 => win::key(0xB0),
        3 => win::open("ms-actioncenter:"),
        11 => win::open("ms-settings:"),
        4 => win::key(0xAF),
        _ => win::key(0xAE),
    });
    let launcher = Launcher::new()?;
    launcher::setup(&launcher);
    let (menu, bar_ref) = (launcher.as_weak(), bar.as_weak());
    bar.on_menu(move || {
        let (Some(menu), Some(bar)) = (menu.upgrade(), bar_ref.upgrade()) else {
            return;
        };
        if menu.window().is_visible() {
            let _ = menu.hide();
            return;
        }
        let scale = bar.window().scale_factor();
        let px = |v: f32| (v * scale) as i32;
        let _ = menu.show();
        menu.window()
            .set_size(PhysicalSize::new(px(680.0) as u32, px(580.0) as u32));
        menu.window().set_position({
            let m = win::monitor_at(apps::cursor());
            PhysicalPosition::new(m.0 + (m.2 - px(680.0)) / 2, m.1 + (m.3 - px(580.0)) / 2)
        });
        menu.set_adding(false);
        menu.set_hint("Search apps (right-click one to add it to the dock)".into());
        menu.invoke_reset();
        apps::focus(system::find("Launcher"));
    });
    let weak = std::sync::Mutex::new(bar.as_weak());
    system::on_windows_key(move || {
        let _ = weak
            .lock()
            .unwrap()
            .upgrade_in_event_loop(|bar| bar.invoke_menu());
    });
    let sound = Volume::new()?;
    let weak = sound.as_weak();
    sound.on_change(move |level| {
        system::set_volume(level);
        if let Some(sound) = weak.upgrade() {
            sound.set_level(level);
        }
    });
    sound.on_mute(|| win::key(0xAD));
    let (popup, bar_ref) = (sound.as_weak(), bar.as_weak());
    bar.on_volume(move || {
        let (Some(popup), Some(bar)) = (popup.upgrade(), bar_ref.upgrade()) else {
            return;
        };
        if popup.window().is_visible() {
            let _ = popup.hide();
            return;
        }
        let scale = bar.window().scale_factor();
        let px = |v: f32| (v * scale) as i32;
        popup.set_level(system::volume());
        let _ = popup.show();
        popup
            .window()
            .set_size(PhysicalSize::new(px(280.0) as u32, px(52.0) as u32));
        popup
            .window()
            .set_position(PhysicalPosition::new(win::screen().0 - px(288.0), px(40.0)));
    });
    let speaker = sound.as_weak();
    let menu = launcher.as_weak();
    let month = Calendar::new()?;
    calendar::setup(&month);
    let (popup, bar_ref) = (month.as_weak(), bar.as_weak());
    bar.on_calendar(move || {
        let (Some(popup), Some(bar)) = (popup.upgrade(), bar_ref.upgrade()) else {
            return;
        };
        if popup.window().is_visible() {
            let _ = popup.hide();
            return;
        }
        let scale = bar.window().scale_factor();
        let px = |v: f32| (v * scale) as i32;
        let _ = popup.show();
        popup
            .window()
            .set_size(PhysicalSize::new(px(300.0) as u32, px(300.0) as u32));
        popup.window().set_position(PhysicalPosition::new(
            (win::screen().0 - px(300.0)) / 2,
            px(190.0),
        ));
        popup.invoke_step(0);
    });
    let calendar_weak = month.as_weak();
    bar.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    let items: Rc<RefCell<Vec<(String, Option<apps::Window>)>>> = Default::default();
    let clicked = items.clone();
    dock.on_launch(move |i| {
        if let Some((path, window)) = clicked.borrow().get(i as usize) {
            match window {
                Some(window) => apps::focus(*window),
                None => {
                    let _ = std::process::Command::new(path).spawn();
                }
            }
        }
    });

    let options = DockMenu::new()?;
    let chosen: Rc<RefCell<(String, Option<apps::Window>)>> = Default::default();
    let (popup, dock_ref, all, pick) = (
        options.as_weak(),
        dock.as_weak(),
        items.clone(),
        chosen.clone(),
    );
    dock.on_quit_app(move |i| {
        let (Some(popup), Some(dock)) = (popup.upgrade(), dock_ref.upgrade()) else {
            return;
        };
        let Some(item) = all.borrow().get(i as usize).cloned() else {
            return;
        };
        popup.set_pinned(pins::contains(&item.0));
        popup.set_running(item.1.is_some());
        *pick.borrow_mut() = item;
        let scale = dock.window().scale_factor();
        let px = |v: f32| (v * scale) as i32;
        let _ = popup.show();
        popup
            .window()
            .set_size(PhysicalSize::new(px(180.0) as u32, px(80.0) as u32));
        let (x, y) = apps::cursor();
        popup
            .window()
            .set_position(PhysicalPosition::new(x - px(90.0), y - px(96.0)));
    });
    let (popup, pick) = (options.as_weak(), chosen.clone());
    options.on_pin(move || {
        pins::toggle(&pick.borrow().0);
        if let Some(popup) = popup.upgrade() {
            let _ = popup.hide();
        }
    });
    let popup = options.as_weak();
    options.on_end(move || {
        if let Some(window) = chosen.borrow().1 {
            apps::close(window);
        }
        if let Some(popup) = popup.upgrade() {
            let _ = popup.hide();
        }
    });
    let options_weak = options.as_weak();
    let bar_ref = bar.as_weak();
    dock.on_menu(move || {
        if let Some(bar) = bar_ref.upgrade() {
            bar.invoke_menu();
        }
    });
    let bar_ref = bar.as_weak();
    dock.on_media(move |key| {
        if let Some(bar) = bar_ref.upgrade() {
            bar.invoke_status(key);
        }
    });

    let front = std::sync::Mutex::new(bar.as_weak());
    system::on_file_key(move |window, convert| {
        let weak = front.lock().unwrap().clone();
        std::thread::spawn(move || {
            let paths = preview::selected(window);
            let Some(first) = paths.first().cloned() else {
                return;
            };
            if convert {
                let _ = weak.upgrade_in_event_loop(move |bar| {
                    preview::wheel(paths, bar.window().scale_factor())
                });
            } else {
                let pixels = preview::decode(&first);
                let _ = weak.upgrade_in_event_loop(move |bar| {
                    preview::show(first, pixels, bar.window().scale_factor())
                });
            }
        });
    });
    system::on_close_key(|| {
        let _ = slint::invoke_from_event_loop(preview::close);
    });
    let (menu_bar, picker) = (bar.as_weak(), launcher.as_weak());
    dock.on_add(move || {
        let (Some(bar), Some(picker)) = (menu_bar.upgrade(), picker.upgrade()) else {
            return;
        };
        if !picker.window().is_visible() {
            bar.invoke_menu();
        }
        picker.set_hint("Click apps to add or remove them from the dock. Esc when done.".into());
        picker.set_adding(true);
    });
    media::watch();
    let island = Island::new()?;
    let rows: Rc<RefCell<Vec<(u32, f32, windows::Win32::Media::Audio::ISimpleAudioVolume)>>> =
        Default::default();
    panel::setup(&island);

    let hide_weak = island.as_weak();
    island.on_toggle_hide(move || {
        if let Some(island) = hide_weak.upgrade() {
            let next = !island.get_hidden();
            island.set_hidden(next);
            if next {
                island.set_open(false);
            }
        }
    });

    let drawer_weak = island.as_weak();
    island.on_open_drawer(move |kind| {
        if let Some(island) = drawer_weak.upgrade() {
            let r = island.get_right_panel();
            let l = island.get_left_panel();
            if r == kind {
                island.set_right_panel(0);
            } else if l == kind {
                island.set_left_panel(0);
            } else if r == 0 {
                island.set_right_panel(kind);
            } else {
                island.set_left_panel(kind);
            }
            let msg = match kind {
                1 => "Loading Wi-Fi settings...",
                2 => "Loading Bluetooth settings...",
                _ => "Loading sound devices...",
            };
            flash_status(island.as_weak(), msg, true, 1200);
        }
    });

    let close_drawer_weak = island.as_weak();
    island.on_close_drawer(move |is_right| {
        if let Some(island) = close_drawer_weak.upgrade() {
            if is_right {
                island.set_right_panel(0);
            } else {
                island.set_left_panel(0);
            }
        }
    });

    let audio_weak = island.as_weak();
    island.on_refresh_audio(move || {
        let weak = audio_weak.clone();
        flash_status(weak.clone(), "Loading audio devices...", true, 1200);
        std::thread::spawn(move || {
            let (outs, ins) = list_audio_devices();
            let _ = weak.upgrade_in_event_loop(move |island| {
                island.set_audio_outputs(ModelRc::from(Rc::new(VecModel::from(outs))));
                island.set_audio_inputs(ModelRc::from(Rc::new(VecModel::from(ins))));
                island.set_busy(false);
                island.set_status_text("".into());
            });
        });
    });

    let pick_weak = island.as_weak();
    island.on_pick_audio(move |is_output, name| {
        let kind = if is_output { "Output" } else { "Input" };
        let target = name.to_string();
        let weak = pick_weak.clone();
        flash_status(weak.clone(), &format!("Switching {kind}..."), true, 0);
        std::thread::spawn(move || {
            let ok = audio_switch::set_default_by_name(is_output, &target);
            let (outs, ins) = list_audio_devices();
            let _ = weak.upgrade_in_event_loop(move |island| {
                island.set_audio_outputs(ModelRc::from(Rc::new(VecModel::from(outs))));
                island.set_audio_inputs(ModelRc::from(Rc::new(VecModel::from(ins))));
                island.set_busy(false);
                island.set_status_text(
                    if ok {
                        format!("{kind}: {target}")
                    } else {
                        format!("Failed to switch {kind}")
                    }
                    .into(),
                );
            });
            std::thread::sleep(Duration::from_millis(1200));
            let _ = weak.upgrade_in_event_loop(|island| {
                if !island.get_busy() {
                    island.set_status_text("".into());
                }
            });
        });
    });

    let (list, weak) = (rows.clone(), island.as_weak());
    island.on_mix(move |i, level| {
        let mut list = list.borrow_mut();
        let Some(row) = list.get_mut(i as usize) else {
            return;
        };
        row.1 = level;
        mixer::set(&row.2, level);
        if let Some(island) = weak.upgrade() {
            use slint::Model;
            let model = island.get_mixes();
            if let Some(mut shown) = model.row_data(i as usize) {
                shown.level = level;
                model.set_row_data(i as usize, shown);
            }
        }
    });
    let bar_ref = bar.as_weak();
    let media_status = island.as_weak();
    island.on_media(move |key| {
        match key {
            6 => flash_status(media_status.clone(), "Previous track", false, 800),
            7 => flash_status(media_status.clone(), "Play / Pause", false, 800),
            8 => flash_status(media_status.clone(), "Next track", false, 800),
            1 => flash_status(media_status.clone(), "Toggled mute", false, 800),
            _ => {}
        }
        if let Some(bar) = bar_ref.upgrade() {
            bar.invoke_status(key);
        }
    });
    let weak = island.as_weak();
    island.on_change(move |level| {
        system::set_volume(level);
        if let Some(island) = weak.upgrade() {
            island.set_level(level);
            island.set_status_text(format!("Volume {}%", (level * 100.0).round() as i32).into());
            island.set_busy(false);
        }
        let later = weak.clone();
        Timer::single_shot(Duration::from_millis(900), move || {
            if let Some(island) = later.upgrade() {
                if !island.get_busy() {
                    island.set_status_text("".into());
                }
            }
        });
    });

    let toast = Toast::new()?;
    toast.set_app("".into());
    let toast_weak = toast.as_weak();
    toast.on_dismiss(move || {
        if let Some(toast) = toast_weak.upgrade() {
            let _ = toast.hide();
        }
    });
    let hide_at = Rc::new(std::cell::Cell::new(std::time::Instant::now()));
    let (toast_timer_weak, until) = (toast.as_weak(), hide_at.clone());
    let (send, notes) = std::sync::mpsc::channel::<(String, String)>();
    notices::watch(move |app, text| {
        let _ = send.send((app, text));
    });
    let notice_timer = Timer::default();
    notice_timer.start(TimerMode::Repeated, Duration::from_millis(400), move || {
        let Some(toast) = toast_timer_weak.upgrade() else {
            return;
        };
        if let Ok((app, text)) = notes.try_recv() {
            toast.set_app(app.into());
            toast.set_message(text.into());
            let _ = toast.show();
            let scale = toast.window().scale_factor();
            let (w, h) = ((420.0 * scale) as i32, (74.0 * scale) as i32);
            toast
                .window()
                .set_size(PhysicalSize::new(w as u32, h as u32));
            toast.window().set_position(PhysicalPosition::new(
                (win::screen().0 - w) / 2,
                (36.0 * scale) as i32,
            ));
            desktop::raise("Toast");
            until.set(std::time::Instant::now() + Duration::from_secs(5));
        } else if toast.window().is_visible() && std::time::Instant::now() > until.get() {
            let _ = toast.hide();
        }
    });

    let island_weak = island.as_weak();
    let covered_now = Rc::new(std::cell::Cell::new(false));
    let shared = covered_now.clone();
    let weak = island.as_weak();
    let mut placed: Option<(i32, i32, i32, i32)> = None;
    let moving = Rc::new(std::cell::Cell::new(std::time::Instant::now()));
    let started = moving.clone();
    let mut through: Option<bool> = None;
    let mut last_through_check = std::time::Instant::now() - Duration::from_secs(2);
    let mut raised_for_open = false;
    let fast = Timer::default();
    fast.start(TimerMode::Repeated, Duration::from_millis(16), move || {
        let Some(island) = weak.upgrade() else {
            return;
        };
        let scale = island.window().scale_factor();
        preview::drag_tick(scale);
        let px = |v: f32| (v * scale) as i32;
        let (left, top, screen, _, _) = win::monitor();
        let (x, y) = apps::cursor();
        let (x, y) = (x - left, y - top);

        let drawers_open = island.get_open()
            && (island.get_right_panel() != 0 || island.get_left_panel() != 0);
        let has_left = island.get_open() && island.get_left_panel() != 0;
        let has_right = island.get_open() && island.get_right_panel() != 0;

        let is_hidden = island.get_hidden();
        let at_top_center = (x - screen / 2).abs() <= px(520.0) / 2 && y <= 8;

        let shown = if is_hidden || covered_now.get() {
            island.get_open() || at_top_center
        } else {
            true
        };

        let hover_half_w = if drawers_open {
            let extra = if has_left || has_right { 260.0 } else { 0.0 };
            px(452.0 / 2.0 + extra)
        } else {
            px(452.0) / 2
        };

        let hovering = if island.get_open() {
            let in_top_strip = (x - screen / 2).abs() <= px(520.0) / 2 && y >= 0 && y <= px(44.0);
            let in_panel = (x - screen / 2).abs() <= hover_half_w
                && y >= 0
                && y <= px(island.get_full() + 14.0);
            shown && (in_top_strip || in_panel)
        } else {
            shown && (x - screen / 2).abs() <= px(520.0) / 2 && y >= 0 && y <= px(40.0)
        };

        if hovering && !island.get_open() {
            if through != Some(false) {
                through = Some(false);
                last_through_check = std::time::Instant::now();
                desktop::click_through("Island", false);
            }
            island.set_open(true);
            started.set(std::time::Instant::now());
            if !raised_for_open {
                raised_for_open = true;
                desktop::raise("Island");
            }
        } else if !hovering && island.get_open() {
            island.set_open(false);
            started.set(std::time::Instant::now());
            raised_for_open = false;
        }

        let (width, height) = (px(940.0), px(460.0));
        let next = (
            width,
            height,
            left + (screen - width) / 2,
            top + if shown { 0 } else { -height },
        );
        match placed {
            Some(prev) if prev == next => {}
            Some(prev) => {
                placed = Some(next);
                if prev.0 != next.0 || prev.1 != next.1 {
                    island
                        .window()
                        .set_size(PhysicalSize::new(next.0 as u32, next.1 as u32));
                }
                if prev.2 != next.2 || prev.3 != next.3 {
                    island
                        .window()
                        .set_position(PhysicalPosition::new(next.2, next.3));
                }
            }
            None => {
                placed = Some(next);
                island
                    .window()
                    .set_size(PhysicalSize::new(next.0 as u32, next.1 as u32));
                island
                    .window()
                    .set_position(PhysicalPosition::new(next.2, next.3));
            }
        }

        let closed = !island.get_open()
            && !hovering
            && started.get().elapsed() > Duration::from_millis(400);
        if through != Some(closed) || last_through_check.elapsed() >= Duration::from_secs(1) {
            through = Some(closed);
            last_through_check = std::time::Instant::now();
            desktop::click_through("Island", closed);
        }
    });

    let (bar_weak, dock_weak) = (bar.as_weak(), dock.as_weak());
    let mut cache: HashMap<String, Option<slint::Image>> = HashMap::new();
    let mut shown = Vec::new();
    let mut focused = String::new();
    let (mut covered, mut bar_up, mut dock_up) = (false, true, true);
    let mut bar_at = (0, 0);
    let mut dock_at: Option<(i32, i32, i32, i32)> = None;
    let mixer_elsewhere = screens::setup(&island, &dock);
    let mut tick = move || {
        if moving.get().elapsed() < Duration::from_millis(450) {
            return;
        }
        let (Some(bar), Some(dock)) = (bar_weak.upgrade(), dock_weak.upgrade()) else {
            return;
        };

        bar.set_date(Local::now().format("%a %-d %b, %I:%M %p").to_string().into());
        bar.set_battery(win::battery().into());
        system::show_taskbar(false);

        let pinned = pins::list();
        let running = apps::cached();
        let mut now: Vec<(String, Option<apps::Window>)> = pinned
            .iter()
            .map(|p| {
                (
                    p.clone(),
                    running
                        .iter()
                        .find(|(r, _)| r.eq_ignore_ascii_case(p))
                        .map(|(_, w)| *w),
                )
            })
            .collect();
        for (path, window) in &running {
            if !now.iter().any(|(p, _)| p.eq_ignore_ascii_case(path)) {
                now.push((path.clone(), Some(*window)));
            }
        }
        now.retain(|(p, _)| {
            cache
                .entry(p.clone())
                .or_insert_with(|| win::icon(p).or_else(|| win::file_icon(p)))
                .is_some()
        });
        if let Some(path) = apps::active_path() {
            focused = path;
        }
        if !focused.is_empty() {
            let name = Path::new(&focused)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            bar.set_app(name.into());
            let icon = cache
                .entry(focused.clone())
                .or_insert_with(|| win::icon(&focused));
            bar.set_app_icon(icon.clone().unwrap_or_default());
        }
        bar.set_language(win::language().into());
        desktop::keep_everywhere("Top bar");
        desktop::keep_everywhere("Dock");
        desktop::keep_everywhere("Island");

        let state: Vec<(String, bool, bool)> = now
            .iter()
            .map(|(p, w)| (p.clone(), w.is_some(), p.eq_ignore_ascii_case(&focused)))
            .collect();
        if state != shown {
            let model: Vec<App> = state
                .iter()
                .map(|(p, running, active)| App {
                    icon: cache[p].clone().unwrap_or_default(),
                    running: *running,
                    active: *active,
                })
                .collect();
            dock.set_apps(ModelRc::from(Rc::new(VecModel::from(model))));
            shown = state;
        }
        let count = now.len();
        *items.borrow_mut() = now;

        // Dock stays anchored at the bottom and smoothly slides down/up via `dock.set_shown`
        let scale = dock.window().scale_factor();
        let px = |v: f32| (v * scale) as i32;
        let (left, top, screen, full_height, work_bottom) = win::monitor();
        let (height, tall, width) = (px(32.0), px(76.0), px(count as f32 * 52.0 + 129.0));
        let full = top + full_height;
        let dock_y = work_bottom - tall - px(4.0);
        let (x, y) = apps::cursor();
        if let Some((title, is_covered)) = apps::foreground() {
            covered = is_covered.unwrap_or(covered);
            if let Some(options) = options_weak.upgrade() {
                let _ = options.hide();
            }
            if let Some(speaker) = speaker.upgrade() {
                let _ = speaker.hide();
            }
            if let Some(calendar) = calendar_weak.upgrade() {
                let _ = calendar.hide();
            }
            if let Some(menu) = menu.upgrade() {
                let _ = menu.hide();
            }
            bar.set_active(if title.is_empty() {
                "Desktop".into()
            } else {
                title.into()
            });
        }
        bar_up = !covered || y <= 1 || (bar_up && y < height);
        let over_dock = x >= left + (screen - width) / 2 && x <= left + (screen + width) / 2;
        // Visible whenever no app is covering the screen (matches second screen behavior)
        dock_up = !covered || (over_dock && (y >= full - 6 || (dock_up && y >= dock_y)));

        dock.set_shown(dock_up);

        if bar_at != (screen, height) {
            bar_at = (screen, height);
            bar.window()
                .set_size(PhysicalSize::new(screen as u32, height as u32));
            bar.window()
                .set_position(PhysicalPosition::new(0, -height * 4));
        }
        shared.set(covered);
        if let Some(island) = island_weak.upgrade() {
            if (island.get_open() && island.get_view() == 5) || mixer_elsewhere() {
                if rows.borrow().is_empty() {
                    use slint::Model;
                    *rows.borrow_mut() = mixer::sessions().into_iter().take(6).collect();
                    let mixes: Vec<Mix> = rows
                        .borrow()
                        .iter()
                        .map(|(id, level, _)| Mix {
                            name: apps::process_name(*id).into(),
                            level: *level,
                        })
                        .collect();
                    let _ = island.get_mixes().row_count();
                    island.set_mixes(ModelRc::from(Rc::new(VecModel::from(mixes))));
                }
            } else {
                rows.borrow_mut().clear();
            }
            let (song, artist) = media::now();
            island.set_song(song.into());
            island.set_artist(artist.into());
            island.set_time(Local::now().format("%I:%M %p").to_string().into());
            island.set_battery(win::battery().into());
            island.set_battery_icon(win::battery_icon().into());
            dock.set_back(island.get_back());
            dock.set_accent(island.get_accent());
            dock.set_fore(island.get_fore());
            island.set_charging(win::charging());
        }
        let next = (width, tall, left + (screen - width) / 2, dock_y);
        match dock_at {
            Some(prev) if prev == next => {}
            Some(prev) => {
                dock_at = Some(next);
                if prev.0 != next.0 || prev.1 != next.1 {
                    dock.window()
                        .set_size(PhysicalSize::new(next.0 as u32, next.1 as u32));
                }
                if prev.2 != next.2 || prev.3 != next.3 {
                    dock.window()
                        .set_position(PhysicalPosition::new(next.2, next.3));
                }
            }
            None => {
                dock_at = Some(next);
                dock.window()
                    .set_size(PhysicalSize::new(next.0 as u32, next.1 as u32));
                dock.window()
                    .set_position(PhysicalPosition::new(next.2, next.3));
            }
        }
    };

    let before = system::taskbar_state();
    system::taskbar_setting(1);
    island.show()?;
    let preload = launcher.as_weak();
    Timer::single_shot(Duration::from_millis(1200), move || {
        if let Some(launcher) = preload.upgrade() {
            launcher.invoke_search("".into());
        }
    });
    dock.show()?;
    bar.show()?;
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(150), move || tick());
    let result = slint::run_event_loop();
    system::taskbar_setting(before);
    system::show_taskbar(true);
    desktop::shift_icons(0);
    result
}
