// What the drop-down's buttons show: networks, devices, notes and themes
use crate::{Island, Row};
use slint::{Color, ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::{cell::RefCell, os::windows::process::CommandExt, path::PathBuf, process::Command, rc::Rc};

type Theme = (String, [u8; 9]); // background, accent, words: r g b each

thread_local!(static LAST: RefCell<[Vec<Row>; 2]> = Default::default());

// Older themes had no word colour: give them a readable one
fn full(mut c: Vec<u8>) -> Option<[u8; 9]> {
    if c.len() == 6 {
        let v = if c[0] as u32 + c[1] as u32 + c[2] as u32 > 380 { 20 } else { 244 };
        c.extend([v; 3]);
    }
    c.try_into().ok()
}

fn lines(text: &str, key: &str) -> Option<String> {
    text.lines().map(str::trim).find(|l| l.starts_with(key)).and_then(|l| l.split_once(':')).map(|p| p.1.trim().to_string())
}

fn scan(view: i32) -> Vec<(String, String, bool, bool)> {
    if view == 1 {
        let now = run("netsh", &["wlan", "show", "interfaces"]);
        let joined = lines(&now, "SSID").unwrap_or_default();
        let all = run("netsh", &["wlan", "show", "networks"]);
        let mut found: Vec<_> = all.split("\nSSID ").skip(1).filter_map(|block| {
            let name = block.lines().next()?.split_once(':')?.1.trim().to_string();
            let secure = lines(block, "Authentication").is_some_and(|a| a != "Open");
            let on = name == joined;
            let detail = match (on, secure) { (true, true) => "Connected, secured", (true, false) => "Connected, open", (false, true) => "Secured", _ => "Open" };
            (!name.is_empty()).then(|| (name, detail.to_string(), on, secure))
        }).collect();
        found.sort_by_key(|n| !n.2);
        found
    } else {
        let script = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-PnpDevice -Class Bluetooth -PresentOnly | ? { $_.InstanceId -like 'BTHENUM\\DEV*' -or $_.InstanceId -like 'BTHLE\\DEV*' } | % { $c = (Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName '{83DA6326-97A6-4088-9453-A1923F573B29} 15').Data; \"$($_.FriendlyName)|$c\" }";
        let mut found: Vec<_> = run("powershell", &["-NoProfile", "-Command", script]).lines().filter_map(|l| {
            let (name, state) = l.rsplit_once('|')?;
            let on = state.trim() == "True";
            Some((name.to_string(), if on { "Connected" } else { "Paired" }.to_string(), on, false))
        }).collect();
        found.sort_by_key(|n| !n.2);
        found
    }
}

fn file(name: &str) -> PathBuf {
    std::path::Path::new(&std::env::var("APPDATA").unwrap_or_default()).join(name)
}

fn run(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).creation_flags(0x0800_0000).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn model(items: Vec<String>) -> ModelRc<SharedString> {
    ModelRc::from(Rc::new(VecModel::from(items.into_iter().map(SharedString::from).collect::<Vec<_>>())))
}

fn rows(items: Vec<Row>) -> ModelRc<Row> {
    ModelRc::from(Rc::new(VecModel::from(items)))
}

fn themes() -> Vec<Theme> {
    let Ok(text) = std::fs::read_to_string(file("topbar_themes.txt")) else {
        return [("Midnight", [0, 0, 0, 176, 79, 196]), ("Plum", [42, 18, 56, 214, 122, 232]), ("Ocean", [8, 30, 52, 56, 170, 230]),
            ("Forest", [14, 36, 26, 92, 196, 128]), ("Snow", [240, 240, 244, 120, 80, 200])]
            .into_iter().filter_map(|(n, c)| Some((n.to_string(), full(c.to_vec())?))).collect();
    };
    text.lines().filter_map(|line| {
        let (name, numbers) = line.split_once('=')?;
        Some((name.to_string(), full(numbers.split(',').filter_map(|n| n.parse().ok()).collect())?))
    }).collect()
}

fn store(list: &[Theme]) {
    let text: Vec<String> = list.iter().map(|(n, c)| format!("{n}={}", c.map(|v| v.to_string()).join(","))).collect();
    let _ = std::fs::write(file("topbar_themes.txt"), text.join("\n"));
}

fn paint(island: &Island, c: [u8; 9]) {
    island.set_back(Color::from_rgb_u8(c[0], c[1], c[2]));
    island.set_accent(Color::from_rgb_u8(c[3], c[4], c[5]));
    island.set_fore(Color::from_rgb_u8(c[6], c[7], c[8]));
    let _ = std::fs::write(file("topbar_theme.txt"), c.map(|v| v.to_string()).join(","));
}

fn apply(island: &Island, c: [u8; 9]) {
    paint(island, c);
    let values: Vec<f32> = c.iter().map(|v| *v as f32 / 255.0).collect();
    let shown = island.get_values();
    if shown.row_count() == 9 {
        // Update in place, so the slider being dragged isn't rebuilt
        for (i, v) in values.into_iter().enumerate() {
            shown.set_row_data(i, v);
        }
    } else {
        island.set_values(ModelRc::from(Rc::new(VecModel::from(values))));
    }
}

fn names(island: &Island, list: &[Theme]) {
    island.set_themes(model(list.iter().map(|t| t.0.clone()).collect()));
}

pub fn setup(island: &Island) {
    let list = Rc::new(RefCell::new(themes()));
    let saved: Vec<u8> = std::fs::read_to_string(file("topbar_theme.txt")).unwrap_or_default().split(',').filter_map(|n| n.parse().ok()).collect();
    let now = Rc::new(RefCell::new(full(saved).unwrap_or([0, 0, 0, 176, 79, 196, 244, 244, 245])));
    names(island, &list.borrow());
    apply(island, *now.borrow());
    island.set_notes(std::fs::read_to_string(file("topbar_notes.txt")).unwrap_or_default().into());
    island.on_noted(|text| {
        let _ = std::fs::write(file("topbar_notes.txt"), text.as_str());
    });

    // Listing runs on its own thread, so the drop-down never freezes
    let weak = island.as_weak();
    island.on_select(move |view| {
        let Some(island) = weak.upgrade() else { return };
        island.set_view(view);
        if view != 1 && view != 2 {
            return;
        }
        // Show the last result straight away, then refresh it
        let slot = view as usize - 1;
        LAST.with_borrow(|last| island.set_items(rows(last[slot].clone())));
        let weak = weak.clone();
        std::thread::spawn(move || {
            let on = is_on(view);
            let _ = weak.upgrade_in_event_loop(move |island| island.set_radio_on(on));
            let found = scan(view);
            let _ = weak.upgrade_in_event_loop(move |island| {
                let found: Vec<Row> = found.into_iter().map(|(name, detail, connected, secure)| Row { name: name.into(), detail: detail.into(), connected, secure }).collect();
                LAST.with_borrow_mut(|last| last[slot] = found.clone());
                if island.get_view() == view {
                    island.set_items(rows(found));
                }
            });
        });
    });

    let weak = island.as_weak();
    island.on_radio(move |view, on| {
        let weak = weak.clone();
        std::thread::spawn(move || {
            switch(view, on);
            // Give the adapter a moment, then list again
            std::thread::sleep(std::time::Duration::from_millis(1200));
            let _ = weak.upgrade_in_event_loop(move |island| island.invoke_select(view));
        });
    });

    island.on_act(|view, name, connected| {
        if view != 1 || name.is_empty() {
            crate::win::open(if view == 1 { "ms-availablenetworks:" } else { "ms-actioncenter:controlcenter/bluetooth" });
        } else if connected {
            std::thread::spawn(|| run("netsh", &["wlan", "disconnect"]));
        } else {
            let name = format!("name={name}");
            std::thread::spawn(move || {
                // Fails for a network with no saved password: Windows asks for it then
                let done = Command::new("netsh").args(["wlan", "connect", &name]).creation_flags(0x0800_0000).status();
                if !done.is_ok_and(|s| s.success()) {
                    crate::win::open("ms-availablenetworks:");
                }
            });
        }
    });

    let (weak, all, current) = (island.as_weak(), list.clone(), now.clone());
    island.on_theme(move |i| {
        if let (Some(island), Some(theme)) = (weak.upgrade(), all.borrow().get(i as usize)) {
            *current.borrow_mut() = theme.1;
            island.set_chosen(i);
            apply(&island, theme.1);
        }
    });
    let (weak, current) = (island.as_weak(), now.clone());
    island.on_tune(move |channel, value| {
        let Some(island) = weak.upgrade() else { return };
        let mut c = current.borrow_mut();
        c[(channel as usize).min(8)] = (value * 255.0) as u8;
        apply(&island, *c);
    });
    let (weak, all, current) = (island.as_weak(), list.clone(), now.clone());
    island.on_keep(move || {
        let Some(island) = weak.upgrade() else { return };
        let mut all = all.borrow_mut();
        if all.len() < 10 {
            let number = (1..).find(|n| !all.iter().any(|t| t.0 == format!("Mine {n}"))).unwrap_or(1);
            all.push((format!("Mine {number}"), *current.borrow()));
            store(&all);
            island.set_chosen(all.len() as i32 - 1);
            names(&island, &all);
        }
    });
    let (weak, all) = (island.as_weak(), list);
    island.on_remove(move || {
        let Some(island) = weak.upgrade() else { return };
        let mut all = all.borrow_mut();
        let i = island.get_chosen();
        if i >= 0 && (i as usize) < all.len() {
            all.remove(i as usize);
            store(&all);
            island.set_chosen(-1);
            names(&island, &all);
        }
    });
}

/// The Wi-Fi (view 1) or Bluetooth (view 2) switch.
fn radio(view: i32) -> Option<windows::Devices::Radios::Radio> {
    use windows::Devices::Radios::{Radio, RadioKind};
    let kind = if view == 1 { RadioKind::WiFi } else { RadioKind::Bluetooth };
    let _ = Radio::RequestAccessAsync().and_then(|a| a.join());
    let all = Radio::GetRadiosAsync().and_then(|a| a.join()).ok()?;
    all.into_iter().find(|r| r.Kind().ok() == Some(kind))
}

fn is_on(view: i32) -> bool {
    radio(view).and_then(|r| r.State().ok()) == Some(windows::Devices::Radios::RadioState::On)
}

fn switch(view: i32, on: bool) {
    use windows::Devices::Radios::RadioState;
    if let Some(radio) = radio(view) {
        let _ = radio.SetStateAsync(if on { RadioState::On } else { RadioState::Off }).and_then(|a| a.join());
    }
}
