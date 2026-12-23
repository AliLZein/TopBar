// A drop-down and dock for every extra monitor, all inside this one program.
// They mirror the main ones: same data going in, same actions coming out.
use crate::{apps, desktop, win, Dock, Island};
use slint::{ComponentHandle, PhysicalPosition, PhysicalSize, Timer, TimerMode};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

struct Screen {
    island: Island,
    dock: Dock,
    at: (i32, i32),
    name: String,
    placed: Cell<Option<(i32, i32, i32, i32)>>,
    dock_placed: Cell<Option<(i32, i32, i32, i32)>>,
    changed: Cell<Instant>,
    through: Cell<Option<(bool, u64)>>,
}

macro_rules! copy {
    ($from:ident, $to:expr, $($get:ident => $set:ident),+) => { $( $to.$set($from.$get()); )+ };
}

/// Returns a check for whether any of these has its volume mixer open.
pub fn setup(main: &Island, main_dock: &Dock) -> Rc<dyn Fn() -> bool> {
    let mut screens = Vec::new();
    for (number, at) in win::other_monitors().into_iter().enumerate() {
        let (Ok(island), Ok(dock)) = (Island::new(), Dock::new()) else {
            continue;
        };
        let name = format!("Island{number}");
        island.set_name(name.clone().into());
        dock.set_name(format!("Dock{number}").into());

        // Pass every action on to the main one, which does the work
        macro_rules! forward {
            ($source:expr, $main:expr, $on:ident, $invoke:ident ( $($arg:ident),* )) => {{
                let main = $main.as_weak();
                $source.$on(move |$($arg),*| {
                    if let Some(main) = main.upgrade() {
                        main.$invoke($($arg),*);
                    }
                });
            }};
        }
        forward!(island, main, on_media, invoke_media(key));
        forward!(island, main, on_change, invoke_change(level));
        forward!(island, main, on_mix, invoke_mix(row, level));
        forward!(island, main, on_act, invoke_act(view, item, on));
        forward!(island, main, on_radio, invoke_radio(view, on));
        forward!(island, main, on_theme, invoke_theme(i));
        forward!(island, main, on_tune, invoke_tune(i, value));
        forward!(island, main, on_keep, invoke_keep());
        forward!(island, main, on_remove, invoke_remove());
        forward!(dock, main_dock, on_menu, invoke_menu());
        forward!(dock, main_dock, on_launch, invoke_launch(i));
        forward!(dock, main_dock, on_add, invoke_add());
        forward!(dock, main_dock, on_quit_app, invoke_quit_app(i));
        let (own, main_weak) = (island.as_weak(), main.as_weak());
        island.on_select(move |view| {
            if let (Some(own), Some(main)) = (own.upgrade(), main_weak.upgrade()) {
                own.set_view(view);
                main.invoke_select(view);
            }
        });
        let main_weak = main.as_weak();
        island.on_noted(move |text| {
            if let Some(main) = main_weak.upgrade() {
                main.set_notes(text.clone());
                main.invoke_noted(text);
            }
        });
        let _ = dock.show();
        let _ = island.show();
        screens.push(Screen {
            island,
            dock,
            at,
            name,
            placed: Cell::new(None),
            dock_placed: Cell::new(None),
            changed: Cell::new(Instant::now()),
            through: Cell::new(None),
        });
    }

    let screens = Rc::new(screens);
    let timer = Timer::default();
    let (all, main, main_dock) = (screens.clone(), main.as_weak(), main_dock.as_weak());
    timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
        let (Some(main), Some(main_dock)) = (main.upgrade(), main_dock.upgrade()) else {
            return;
        };
        for screen in all.iter() {
            screen.tick(&main, &main_dock);
        }
    });
    // Lives as long as the program
    std::mem::forget(timer);
    Rc::new(move || {
        screens
            .iter()
            .any(|s| s.island.get_open() && s.island.get_view() == 5)
    })
}

impl Screen {
    fn tick(&self, main: &Island, main_dock: &Dock) {
        let (island, dock) = (&self.island, &self.dock);
        let (left, top, width, height, work_bottom) = win::monitor_at(self.at);
        let (x, y) = apps::cursor();
        let (cx, cy) = (x - left, y - top);
        let scale = island.window().scale_factor();
        let px = |v: f32| (v * scale) as i32;
        let covered = apps::covered(self.at);

        // Copying costs nothing when a value hasn't changed
        if self.changed.get().elapsed() > Duration::from_millis(450) {
            copy!(
                main,
                island,
                get_song => set_song,
                get_artist => set_artist,
                get_time => set_time,
                get_battery => set_battery,
                get_battery_icon => set_battery_icon,
                get_charging => set_charging,
                get_level => set_level,
                get_mixes => set_mixes,
                get_items => set_items,
                get_themes => set_themes,
                get_chosen => set_chosen,
                get_values => set_values,
                get_back => set_back,
                get_fore => set_fore,
                get_accent => set_accent,
                get_radio_on => set_radio_on,
                get_notes => set_notes
            );
            copy!(
                main_dock,
                dock,
                get_apps => set_apps,
                get_back => set_back,
                get_fore => set_fore,
                get_accent => set_accent
            );
        }

        let (w, h) = if island.get_open() {
            (420.0, island.get_full())
        } else {
            (520.0, 40.0)
        };
        let shown = !covered || island.get_open() || cy <= 2;
        let hovering = shown
            && cx >= 0
            && cx < width
            && (cx - width / 2).abs() <= px(w) / 2
            && cy >= 0
            && cy <= px(h);
        if hovering != island.get_open()
            && (hovering || island.get_view() == 0 || apps::foreground().is_some())
        {
            island.set_open(hovering);
            if !hovering {
                island.set_view(0);
            }
            self.changed.set(Instant::now());
            desktop::raise(&self.name);
        }
        let (ww, wh) = (px(520.0), px(460.0));
        let next = (ww, wh, left + (width - ww) / 2, top + if shown { 0 } else { -wh });
        match self.placed.get() {
            Some(prev) if prev == next => {}
            Some(prev) => {
                self.placed.set(Some(next));
                if prev.0 != next.0 || prev.1 != next.1 {
                    island
                        .window()
                        .set_size(PhysicalSize::new(ww as u32, wh as u32));
                }
                if prev.2 != next.2 || prev.3 != next.3 {
                    island
                        .window()
                        .set_position(PhysicalPosition::new(next.2, next.3));
                }
            }
            None => {
                self.placed.set(Some(next));
                island
                    .window()
                    .set_size(PhysicalSize::new(ww as u32, wh as u32));
                island
                    .window()
                    .set_position(PhysicalPosition::new(next.2, next.3));
            }
        }

        let closed = !island.get_open() && self.changed.get().elapsed() > Duration::from_millis(400);
        let key = (closed, self.changed.get().elapsed().as_secs());
        if self.through.get() != Some(key) {
            self.through.set(Some(key));
            desktop::keep_everywhere(&self.name);
            desktop::click_through(&self.name, closed);
        }

        // Dock
        let scale = dock.window().scale_factor();
        let px = |v: f32| (v * scale) as i32;
        use slint::Model;
        let count = dock.get_apps().row_count();
        let (dw, dh) = (px(count as f32 * 52.0 + 129.0), px(64.0));
        let resting = work_bottom - dh - px(8.0);
        let up = !covered
            || ((cx - width / 2).abs() <= dw / 2
                && (cy >= height - 2
                    || (self.dock_placed.get().is_some_and(|p| p.3 == resting) && y >= resting)));
        let next = (
            dw,
            dh,
            left + (width - dw) / 2,
            if up { resting } else { top + height },
        );
        match self.dock_placed.get() {
            Some(prev) if prev == next => {}
            Some(prev) => {
                self.dock_placed.set(Some(next));
                if prev.0 != next.0 || prev.1 != next.1 {
                    dock.window()
                        .set_size(PhysicalSize::new(dw as u32, dh as u32));
                }
                if prev.2 != next.2 || prev.3 != next.3 {
                    dock.window()
                        .set_position(PhysicalPosition::new(next.2, next.3));
                }
            }
            None => {
                self.dock_placed.set(Some(next));
                dock.window()
                    .set_size(PhysicalSize::new(dw as u32, dh as u32));
                dock.window()
                    .set_position(PhysicalPosition::new(next.2, next.3));
            }
        }
    }
}
