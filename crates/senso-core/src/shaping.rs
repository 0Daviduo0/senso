//! Settings of the active profile, shared with the reader threads.
//!
//! The tray thread publishes a new [`Shaper`] and light when the active
//! profile or its files change. Reader threads compare a generation counter
//! on every report, an atomic load, and take the lock only when it moved.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use senso_shape::{Config, Shaper};

use crate::profiles::Light;

#[derive(Clone)]
pub struct Published {
    pub shaper: Arc<Shaper>,
    pub light: Light,
}

pub struct ShapeStore {
    current: Mutex<Published>,
    generation: AtomicU64,
}

impl ShapeStore {
    pub fn new() -> Self {
        Self {
            current: Mutex::new(Published {
                shaper: Arc::new(Shaper::new(&Config::default())),
                light: Light::default(),
            }),
            generation: AtomicU64::new(1),
        }
    }

    pub fn publish(&self, config: &Config, light: Light) {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        *current = Published {
            shaper: Arc::new(Shaper::new(config)),
            light,
        };
        self.generation.fetch_add(1, Ordering::Release);
    }

    /// Refreshes `cached` when something newer was published. Returns true
    /// when it did.
    pub fn refresh(&self, cached: &mut (u64, Published)) -> bool {
        let generation = self.generation.load(Ordering::Acquire);
        if generation == cached.0 {
            return false;
        }
        let current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        *cached = (generation, current.clone());
        true
    }

    /// A value that [`Self::refresh`] always replaces.
    pub fn stale() -> (u64, Published) {
        (
            0,
            Published {
                shaper: Arc::new(Shaper::new(&Config::default())),
                light: Light::default(),
            },
        )
    }
}
