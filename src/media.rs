use std::{sync::Mutex, time::Duration};
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;

static NOW: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));

/// Title and artist of what's playing, empty if nothing is.
pub fn now() -> (String, String) {
    NOW.lock().unwrap().clone()
}

// Runs on its own thread so waiting on Windows never freezes the bar
pub fn watch() {
    std::thread::spawn(|| loop {
        let found = read().unwrap_or_default();
        *NOW.lock().unwrap() = found;
        std::thread::sleep(Duration::from_secs(1));
    });
}

fn read() -> Option<(String, String)> {
    let session = Manager::RequestAsync().ok()?.join().ok()?.GetCurrentSession().ok()?;
    let info = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    Some((info.Title().ok()?.to_string(), info.Artist().ok()?.to_string()))
}
