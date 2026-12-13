//! Settings of the active profile, shared with the reader threads.
//!
//! The tray thread publishes a new [`Shaper`] and light when the active
//! profile or its files change, one for controllers without settings of
//! their own and one per controller with a file. Reader threads compare a
//! generation counter on every report, an atomic load, and take the lock
//! only when it moved.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use senso_shape::Shaper;

use crate::profiles::{Active, Light, Tuning};

#[derive(Clone)]
pub struct Published {
    pub shaper: Arc<Shaper>,
    pub light: Light,
    /// Gyro reading at rest measured for this controller, if any.
    pub gyro_bias: Option<[i16; 3]>,
}

impl Published {
    fn new(t: &Tuning) -> Self {
        Self {
            shaper: Arc::new(Shaper::new(&t.config)),
            light: t.light,
            gyro_bias: t.gyro_bias,
        }
    }
}

struct Current {
    base: Published,
    controllers: HashMap<String, Published>,
}

pub struct ShapeStore {
    current: Mutex<Current>,
    generation: AtomicU64,
}

impl ShapeStore {
    pub fn new() -> Self {
        Self {
            current: Mutex::new(Current {
                base: Published::new(&Tuning::default()),
                controllers: HashMap::new(),
            }),
            generation: AtomicU64::new(1),
        }
    }

    pub fn publish(&self, active: &Active) {
        // Built before taking the lock, so readers wait only for the swap.
        let next = Current {
            base: Published::new(&active.base),
            controllers: active
                .controllers
                .iter()
                .map(|(serial, t)| (serial.clone(), Published::new(t)))
                .collect(),
        };
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = next;
        self.generation.fetch_add(1, Ordering::Release);
    }

    /// Refreshes `cached` with what applies to the controller `serial`
    /// when something newer was published. Returns true when it did.
    pub fn refresh(&self, cached: &mut (u64, Published), serial: &str) -> bool {
        let generation = self.generation.load(Ordering::Acquire);
        if generation == cached.0 {
            return false;
        }
        let current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let p = current.controllers.get(serial).unwrap_or(&current.base);
        *cached = (generation, p.clone());
        true
    }

    /// A value that [`Self::refresh`] always replaces.
    pub fn stale() -> (u64, Published) {
        (0, Published::new(&Tuning::default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use senso_shape::Config;

    #[test]
    fn controllers_get_their_own() {
        let store = ShapeStore::new();
        let own = Tuning {
            config: Config::parse("left.inner=30%").0,
            gyro_bias: Some([1, 2, 3]),
            ..Tuning::default()
        };
        store.publish(&Active {
            profile: None,
            virtual_mode: true,
            forced_by: None,
            base: Tuning::default(),
            controllers: vec![("abc".into(), own)],
        });
        let mut mine = ShapeStore::stale();
        let mut other = ShapeStore::stale();
        assert!(store.refresh(&mut mine, "abc"));
        assert!(store.refresh(&mut other, "xyz"));
        assert_eq!(mine.1.gyro_bias, Some([1, 2, 3]));
        assert!(!mine.1.shaper.is_identity());
        assert_eq!(other.1.gyro_bias, None);
        assert!(other.1.shaper.is_identity());
        assert!(!store.refresh(&mut mine, "abc"));
    }
}
