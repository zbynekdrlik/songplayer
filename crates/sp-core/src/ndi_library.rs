//! #423: which library SongPlayer sends and receives NDI with.
//!
//! The setting is a CHOICE of two, never a path: settings are written over the
//! LAN, and a path there would let any computer on it make SongPlayer load any
//! DLL. Which version of nstack is in use is decided on the computer, by what
//! lies at [`NSTACK_FILE`]. Read once, at SongPlayer's start.

/// The setting ([`ndi_library`]).
pub const SETTING_NDI_LIBRARY: &str = "ndi_library";

/// The one file [`NdiLibrary::Nstack`] opens.
pub const NSTACK_FILE: &str = r"C:\ProgramData\nstack\current\nstack.dll";

/// The two libraries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NdiLibrary {
    /// The closed library installed on the computer (`NDI_RUNTIME_DIR_V6`).
    #[default]
    Ndi,
    /// nstack, our own.
    Nstack,
}

impl NdiLibrary {
    /// The setting's and the status's word: `ndi` or `nstack`.
    pub fn as_str(self) -> &'static str {
        match self {
            NdiLibrary::Ndi => "ndi",
            NdiLibrary::Nstack => "nstack",
        }
    }
}

/// A stored `ndi_library`: exactly `nstack` (trimmed) is ours; anything else,
/// absent included, is the closed library.
pub fn ndi_library(raw: Option<&str>) -> NdiLibrary {
    if raw.is_some_and(|v| v.trim() == NdiLibrary::Nstack.as_str()) {
        NdiLibrary::Nstack
    } else {
        NdiLibrary::Ndi
    }
}

/// Whether the nstack that calls itself `version` keeps NDI to the allowed
/// networks (`adapters.allowed`): 0.4.0 or newer, and it says so as
/// `nstack <major>.<minor>.<patch>`. NDI must never appear on the Dante
/// network, so an older or an unreadable one is not used.
pub fn nstack_keeps_the_networks(version: &str) -> bool {
    let mut words = version.split_whitespace();
    if words.next() != Some("nstack") {
        return false;
    }
    let number = words.next().unwrap_or_default();
    let mut parts = number.split('.').map(str::parse::<u32>);
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) => (major, minor) >= (0, 4),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_nstack_from_0_4_on_keeps_the_networks() {
        for good in [
            "nstack 0.4.0",
            "nstack 0.10.2 (x64)",
            "nstack 1.0.0",
            " nstack 2.1.0",
        ] {
            assert!(nstack_keeps_the_networks(good), "{good:?}");
        }
        for bad in [
            "nstack 0.3.9",
            "nstack 0",
            "nstack",
            "nstack x.4",
            "nstack 1.x",
            "",
            "0.4.0",
            "NDI SDK 6.1.1",
        ] {
            assert!(!nstack_keeps_the_networks(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_closed_library_is_used_unless_the_setting_names_nstack() {
        assert_eq!(SETTING_NDI_LIBRARY, "ndi_library");
        assert_eq!(ndi_library(None), NdiLibrary::Ndi);
        assert_eq!(ndi_library(Some(" nstack\n")), NdiLibrary::Nstack);
        for other in ["", "ndi", "NSTACK", r"C:\x\nstack.dll", NSTACK_FILE] {
            assert_eq!(ndi_library(Some(other)), NdiLibrary::Ndi, "{other:?}");
        }
        assert_eq!(NdiLibrary::default().as_str(), "ndi");
        assert_eq!(NdiLibrary::Nstack.as_str(), "nstack");
    }
}
