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

#[cfg(test)]
mod tests {
    use super::*;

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
