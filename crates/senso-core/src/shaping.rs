//! Live shaping settings.
//!
//! The tray thread checks `core.ini` once a second and publishes a new
//! [`Shaper`] when the file changed. Reader threads compare a generation
//! counter on every report, an atomic load, and take the lock only when it
//! moved.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use senso_shape::{Config, Shaper, config};

use crate::log::log;

pub struct ShapeStore {
    shaper: Mutex<Arc<Shaper>>,
    generation: AtomicU64,
    stamp: Mutex<Option<SystemTime>>,
}

fn modified() -> Option<SystemTime> {
    config::path()
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
}

impl ShapeStore {
    pub fn load() -> Self {
        let store = Self {
            shaper: Mutex::new(Arc::new(Shaper::new(&Config::default()))),
            generation: AtomicU64::new(0),
            stamp: Mutex::new(None),
        };
        store.reload_if_changed();
        store
    }

    /// Reads `core.ini` again when its modification time changed.
    pub fn reload_if_changed(&self) {
        let now = modified();
        {
            let mut stamp = self.stamp.lock().unwrap_or_else(|e| e.into_inner());
            if *stamp == now && self.generation.load(Ordering::Relaxed) > 0 {
                return;
            }
            *stamp = now;
        }
        let (config, problems) = Config::parse(&config::read());
        for p in &problems {
            log!("core.ini: {p}");
        }
        let shaper = Shaper::new(&config);
        let mut current = self.shaper.lock().unwrap_or_else(|e| e.into_inner());
        if self.generation.load(Ordering::Relaxed) > 0 && **current == shaper {
            return;
        }
        let lines = config.to_lines();
        if lines.is_empty() {
            log!("shaping: off");
        } else {
            log!("shaping: {}", lines.join(", "));
        }
        *current = Arc::new(shaper);
        self.generation.fetch_add(1, Ordering::Release);
    }

    /// Refreshes `cached` when a newer shaper was published.
    pub fn refresh(&self, cached: &mut (u64, Arc<Shaper>)) {
        let generation = self.generation.load(Ordering::Acquire);
        if generation != cached.0 {
            let current = self.shaper.lock().unwrap_or_else(|e| e.into_inner());
            *cached = (generation, current.clone());
        }
    }
}
