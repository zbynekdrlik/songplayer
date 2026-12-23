//! Who may open the host's pipe: this PC's user and Windows, nobody else. The
//! host has a plain token and SongPlayer perhaps an admin's; without this the
//! pipe would belong to the admins and the host could not open it.

use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::FALSE;
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::core::HSTRING;

use super::token::{Local, own_user};

/// The rights of a new pipe. Windows copies them when it makes the pipe.
pub struct Rights {
    attributes: SECURITY_ATTRIBUTES,
    _descriptor: Local,
}

impl Rights {
    pub fn new() -> Result<Self, String> {
        let fail = |e| format!("the rights of the host's pipe: {e}");
        let user = own_user().map_err(fail)?;
        // The label lets a process without admin rights write to it.
        let text = HSTRING::from(format!("D:P(A;;GA;;;{user})(A;;GA;;;SY)S:(ML;;NW;;;ME)"));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the text ends with a zero; the descriptor is owned at once.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &text,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(fail)?;
        Ok(Self {
            attributes: SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: FALSE,
            },
            _descriptor: Local(descriptor.0),
        })
    }

    /// A SECURITY_ATTRIBUTES, valid while this value lives.
    pub fn as_ptr(&mut self) -> *mut c_void {
        (&raw mut self.attributes).cast()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_user_gets_the_rights() {
        let mut rights = Rights::new().unwrap();
        assert!(!rights.as_ptr().is_null());
        assert!(!rights.attributes.lpSecurityDescriptor.0.is_null());
    }
}
