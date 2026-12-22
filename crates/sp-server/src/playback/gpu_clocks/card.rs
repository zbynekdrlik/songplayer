//! #317: the card whose clocks are held, as the worker sees it: NVIDIA's
//! NVML on Windows (`win.rs`), a scripted one in the tests (`fake.rs`).

/// Why the card did not do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardError {
    /// The card or its driver does not have this at all (NVML's
    /// `NVML_ERROR_NOT_SUPPORTED`): nothing is wrong with the session.
    Unsupported(String),
    /// Anything else (no permission, a lost card, a reloaded driver): the
    /// card is opened anew before the next try.
    Failed(String),
}

impl CardError {
    /// The reason, for the status and the log.
    pub fn why(&self) -> &str {
        match self {
            Self::Unsupported(why) | Self::Failed(why) => why,
        }
    }
}

/// The card's clocks now, MHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clocks {
    pub graphics_mhz: u32,
    pub memory_mhz: u32,
    /// What limits the clocks now (NVML's clocks event reasons, a bit mask);
    /// `None` when the card or its driver cannot say.
    pub reasons: Option<u64>,
}

/// One NVIDIA card. Every call blocks (a driver call) and can crash the
/// process during a driver reset: only the helper process makes them
/// (`helper.rs`).
pub trait Card {
    /// Its name, for the log.
    fn name(&self) -> &str;
    /// Its highest graphics clock.
    fn max_graphics(&mut self) -> Result<u32, CardError>;
    /// The memory clocks it supports.
    fn memory_clocks(&mut self) -> Result<Vec<u32>, CardError>;
    /// The graphics clocks it supports at `memory_mhz`.
    fn graphics_clocks(&mut self, memory_mhz: u32) -> Result<Vec<u32>, CardError>;
    /// Fix the graphics clock at `mhz`.
    fn lock_graphics(&mut self, mhz: u32) -> Result<(), CardError>;
    /// Fix the memory clock at `mhz`.
    fn lock_memory(&mut self, mhz: u32) -> Result<(), CardError>;
    /// Leave the graphics clock to the driver again.
    fn free_graphics(&mut self) -> Result<(), CardError>;
    /// Leave the memory clock to the driver again.
    fn free_memory(&mut self) -> Result<(), CardError>;
    /// The clocks it runs at now.
    fn clocks(&mut self) -> Result<Clocks, CardError>;
}

/// What looking for the card found.
pub enum Opened {
    Card(Box<dyn Card>),
    /// No NVIDIA card or no NVIDIA driver on this PC.
    NoNvidia(String),
    /// There is a driver, but no card could be opened.
    Failed(String),
}
