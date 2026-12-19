//! #317, tests: a scripted card. It behaves as NVML's: a fixed clock reads
//! as fixed, a freed one as [`FREE`], and every call is recorded.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::card::{Card, CardError, Clocks, Opened};

/// The clocks of a card nobody holds (boosting).
pub const FREE: Clocks = Clocks {
    graphics_mhz: 1950,
    memory_mhz: 9251,
};

/// What the card does and what it was asked.
#[derive(Debug, Default)]
pub struct Script {
    /// What an open answers instead of the card.
    pub absent: Option<String>,
    pub unopenable: Option<String>,
    pub memory: Vec<u32>,
    pub graphics: Vec<u32>,
    pub max_graphics: u32,
    /// What a call answers instead of doing it, by the call's name.
    pub refusals: Vec<(&'static str, CardError)>,
    /// The fixed clocks.
    pub graphics_lock: Option<u32>,
    pub memory_lock: Option<u32>,
    /// Every call that changes a clock, in order.
    pub calls: Vec<String>,
    /// The memory clock the graphics clocks were asked at.
    pub asked_at: Option<u32>,
    /// Cards opened, and those still open.
    pub opened: u32,
    pub open_now: u32,
    /// Reads of the current clocks.
    pub reads: u32,
}

/// The script, shared by the test and the worker.
#[derive(Debug, Clone, Default)]
pub struct Fake(Arc<Mutex<Script>>);

impl Fake {
    /// A card like SNV's, with a few clocks.
    pub fn rtx() -> Self {
        let fake = Self::default();
        {
            let mut s = fake.script();
            s.memory = vec![9501, 9251, 5001, 810, 405];
            s.graphics = vec![2100, 1800, 1785, 1770, 210];
            s.max_graphics = 2100;
        }
        fake
    }

    pub fn script(&self) -> MutexGuard<'_, Script> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `call` answers `error` from now on.
    pub fn refuse(&self, call: &'static str, error: CardError) {
        self.allow(call);
        self.script().refusals.push((call, error));
    }

    /// `call` does its work again.
    pub fn allow(&self, call: &'static str) {
        self.script().refusals.retain(|(name, _)| *name != call);
    }

    /// The changing calls since the last look.
    pub fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.script().calls)
    }

    /// What looks for the card (the worker's `open`).
    pub fn opener(&self) -> impl FnMut() -> Opened + Send + 'static {
        let fake = self.clone();
        move || fake.open()
    }

    fn open(&self) -> Opened {
        let mut s = self.script();
        s.opened += 1;
        if let Some(why) = &s.absent {
            return Opened::NoNvidia(why.clone());
        }
        if let Some(why) = &s.unopenable {
            return Opened::Failed(why.clone());
        }
        s.open_now += 1;
        drop(s);
        Opened::Card(Box::new(FakeCard(self.clone())))
    }
}

struct FakeCard(Fake);

impl FakeCard {
    /// The script, unless `call` is refused.
    fn asked(&self, call: &str) -> Result<MutexGuard<'_, Script>, CardError> {
        let s = self.0.script();
        match s.refusals.iter().find(|(name, _)| *name == call) {
            Some((_, error)) => Err(error.clone()),
            None => Ok(s),
        }
    }
}

impl Drop for FakeCard {
    fn drop(&mut self) {
        self.0.script().open_now -= 1;
    }
}

impl Card for FakeCard {
    fn name(&self) -> &str {
        "RTX"
    }

    fn max_graphics(&mut self) -> Result<u32, CardError> {
        Ok(self.asked("max_graphics")?.max_graphics)
    }

    fn memory_clocks(&mut self) -> Result<Vec<u32>, CardError> {
        Ok(self.asked("memory_clocks")?.memory.clone())
    }

    fn graphics_clocks(&mut self, memory_mhz: u32) -> Result<Vec<u32>, CardError> {
        let mut s = self.asked("graphics_clocks")?;
        s.asked_at = Some(memory_mhz);
        Ok(s.graphics.clone())
    }

    fn lock_graphics(&mut self, mhz: u32) -> Result<(), CardError> {
        let mut s = self.asked("lock_graphics")?;
        s.calls.push(format!("graphics {mhz}"));
        s.graphics_lock = Some(mhz);
        Ok(())
    }

    fn lock_memory(&mut self, mhz: u32) -> Result<(), CardError> {
        let mut s = self.asked("lock_memory")?;
        s.calls.push(format!("memory {mhz}"));
        s.memory_lock = Some(mhz);
        Ok(())
    }

    fn free_graphics(&mut self) -> Result<(), CardError> {
        let mut s = self.asked("free_graphics")?;
        s.calls.push("free graphics".to_string());
        s.graphics_lock = None;
        Ok(())
    }

    fn free_memory(&mut self) -> Result<(), CardError> {
        let mut s = self.asked("free_memory")?;
        s.calls.push("free memory".to_string());
        s.memory_lock = None;
        Ok(())
    }

    fn clocks(&mut self) -> Result<Clocks, CardError> {
        let mut s = self.asked("clocks")?;
        s.reads += 1;
        Ok(Clocks {
            graphics_mhz: s.graphics_lock.unwrap_or(FREE.graphics_mhz),
            memory_mhz: s.memory_lock.unwrap_or(FREE.memory_mhz),
        })
    }
}
