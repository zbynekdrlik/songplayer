//! The host runs without admin rights, whatever its starter has. An elevated
//! starter gives it a filtered copy of its own token, as UAC does at a logon:
//! no admin group, no privileges, medium integrity.
//!
//! Chromium would otherwise do this in its own way: started with the elevated
//! half of a UAC account it starts itself a second time and ends the first
//! process (`MaybeAutoDeElevate` in `chrome_browser_main_win.cc`), which its
//! starter takes for the end of the browser.

use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;

use windows::Win32::Foundation::{BOOL, HANDLE, HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, NO_MULTIPLE_TRUSTEE, SDDL_REVISION_1,
    SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_USER,
    TRUSTEE_W,
};
use windows::Win32::Security::{
    ACL, CheckTokenMembership, CreateRestrictedToken, CreateWellKnownSid,
    DACL_SECURITY_INFORMATION, DISABLE_MAX_PRIVILEGE, GetSecurityDescriptorDacl,
    GetTokenInformation, LUA_TOKEN, PSECURITY_DESCRIPTOR, PSID, SECURITY_MAX_SID_SIZE,
    SID_AND_ATTRIBUTES, SUB_CONTAINERS_AND_OBJECTS_INHERIT, SetTokenInformation,
    TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DEFAULT_DACL, TOKEN_DUPLICATE,
    TOKEN_MANDATORY_LABEL, TOKEN_OWNER, TOKEN_QUERY, TOKEN_USER, TokenDefaultDacl,
    TokenIntegrityLevel, TokenOwner, TokenUser, WELL_KNOWN_SID_TYPE, WinBuiltinAdministratorsSid,
    WinMediumLabelSid,
};
use windows::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
use windows::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PWSTR};

use super::{Owned, processes, room};

/// Windows' own account: a copy of its token is still Windows itself.
const SYSTEM: &str = "S-1-5-18";

/// Memory that Windows gave and wants back.
pub(super) struct Local(pub(super) *mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: this value alone owns the block, which came from LocalAlloc.
        unsafe { LocalFree(HLOCAL(self.0)) };
    }
}

fn win32(code: WIN32_ERROR) -> windows::core::Result<()> {
    code.ok()
}

/// A well-known SID in 8-byte aligned room.
fn known(kind: WELL_KNOWN_SID_TYPE) -> windows::core::Result<Vec<u64>> {
    let mut sid = room(SECURITY_MAX_SID_SIZE as usize);
    let mut size = SECURITY_MAX_SID_SIZE;
    // SAFETY: the room is writable for `size` bytes.
    unsafe {
        CreateWellKnownSid(
            kind,
            PSID::default(),
            PSID(sid.as_mut_ptr().cast()),
            &mut size,
        )
    }?;
    Ok(sid)
}

fn sid(room: &[u64]) -> PSID {
    PSID(room.as_ptr().cast_mut().cast())
}

/// Whether this process has the rights of an admin now.
pub fn am_admin() -> Result<bool, String> {
    let ask = || {
        let admins = known(WinBuiltinAdministratorsSid)?;
        let mut member = BOOL(0);
        // SAFETY: no token means this process' own; the SID is whole.
        unsafe { CheckTokenMembership(HANDLE::default(), sid(&admins), &mut member) }?;
        Ok(member.as_bool())
    };
    ask().map_err(|e: windows::core::Error| format!("asking for admin rights: {e}"))
}

/// Refuse to go on as an admin: a browser shows foreign pages.
pub fn refuse_admin() -> Result<(), String> {
    let me = processes::describe(std::process::id())?;
    if am_admin()? || me.elevated || !["medium", "low"].contains(&me.integrity.as_str()) {
        return Err(format!(
            "the host must not run with admin rights (integrity {}, elevated {})",
            me.integrity, me.elevated
        ));
    }
    Ok(())
}

/// The token for the host: `None` when this process' own is already plain.
pub struct Plain {
    pub token: Owned,
    /// The room of a TOKEN_USER: its SID points into the same room.
    user: Vec<u64>,
}

pub fn plain() -> Result<Option<Plain>, String> {
    let me = processes::describe(std::process::id())?;
    if !am_admin()? && !me.elevated && ["medium", "low"].contains(&me.integrity.as_str()) {
        return Ok(None);
    }
    filtered()
        .map(Some)
        .map_err(|e| format!("making a token without admin rights: {e}"))
}

/// The SID of this process' user, as text.
pub(super) fn own_user() -> windows::core::Result<String> {
    let mut own = HANDLE::default();
    // SAFETY: the pseudo handle needs no closing; the token is owned at once.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut own) }?;
    let own = Owned(own);
    sid_text(user_sid(&user_of(own.0)?))
}

fn filtered() -> Result<Plain, String> {
    let text = |e: windows::core::Error| e.to_string();
    let mut own = HANDLE::default();
    let rights = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT;
    // SAFETY: the pseudo handle needs no closing; the token is owned at once.
    unsafe { OpenProcessToken(GetCurrentProcess(), rights, &mut own) }.map_err(text)?;
    let own = Owned(own);
    let user = user_of(own.0).map_err(text)?;
    let name = sid_text(user_sid(&user)).map_err(text)?;
    if name == SYSTEM {
        return Err("this process runs as SYSTEM, not as a user".to_string());
    }
    let admins = known(WinBuiltinAdministratorsSid).map_err(text)?;
    let off = [SID_AND_ATTRIBUTES {
        Sid: sid(&admins),
        Attributes: 0,
    }];
    let mut token = HANDLE::default();
    // SAFETY: the token is open with TOKEN_DUPLICATE and the SID is whole. The
    // copy is a primary token and owned at once. CreateProcessAsUser takes it
    // without a privilege, because it is filtered from the caller's own.
    unsafe {
        let flags = LUA_TOKEN | DISABLE_MAX_PRIVILEGE;
        CreateRestrictedToken(own.0, flags, Some(&off), None, None, &mut token)
    }
    .map_err(text)?;
    let token = Owned(token);
    settle(&token, user_sid(&user), &name).map_err(text)?;
    Ok(Plain { token, user })
}

/// Medium integrity, and the user in place of the admins as the owner of what
/// the host makes: without it the host could not open its own objects.
fn settle(token: &Owned, user: PSID, name: &str) -> windows::core::Result<()> {
    let medium = known(WinMediumLabelSid)?;
    let label = TOKEN_MANDATORY_LABEL {
        Label: SID_AND_ATTRIBUTES {
            Sid: sid(&medium),
            Attributes: SE_GROUP_INTEGRITY as u32,
        },
    };
    let owner = TOKEN_OWNER { Owner: user };
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let rights = HSTRING::from(format!("D:(A;;GA;;;{name})(A;;GA;;;SY)"));
    let (mut present, mut defaulted) = (BOOL(0), BOOL(0));
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: every struct matches its class and is passed with its own size;
    // the SIDs and the DACL behind them live until the end of the block.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &rights,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
        let _descriptor = Local(descriptor.0);
        GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted)?;
        let default = TOKEN_DEFAULT_DACL { DefaultDacl: dacl };
        let set = |class, value: *const c_void, size: usize| {
            SetTokenInformation(token.0, class, value, size as u32)
        };
        set(
            TokenOwner,
            (&raw const owner).cast(),
            size_of::<TOKEN_OWNER>(),
        )?;
        set(
            TokenDefaultDacl,
            (&raw const default).cast(),
            size_of::<TOKEN_DEFAULT_DACL>(),
        )?;
        set(
            TokenIntegrityLevel,
            (&raw const label).cast(),
            size_of::<TOKEN_MANDATORY_LABEL>(),
        )
    }
}

fn user_of(token: HANDLE) -> windows::core::Result<Vec<u64>> {
    let mut user = room(size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize);
    let size = (user.len() * 8) as u32;
    let mut used = 0;
    // SAFETY: the room is writable for `size` bytes and aligned.
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(user.as_mut_ptr().cast()),
            size,
            &mut used,
        )
    }?;
    Ok(user)
}

fn user_sid(user: &[u64]) -> PSID {
    // SAFETY: `user_of` filled the room with a TOKEN_USER, and it is aligned.
    unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid }
}

fn sid_text(sid: PSID) -> windows::core::Result<String> {
    let mut text = PWSTR::null();
    // SAFETY: the SID is whole; the text ends with a zero and is freed here.
    unsafe {
        ConvertSidToStringSidW(sid, &mut text)?;
        let _text = Local(text.0.cast());
        Ok(text.to_string()?)
    }
}

impl Plain {
    /// Let the host write into a folder of its own that an admin made. Adds the
    /// user to the folder's rights and takes nothing away.
    pub fn allow(&self, folder: &Path) -> Result<(), String> {
        let fail = |e| format!("the rights to {}: {e}", folder.display());
        if folder.parent().is_none() {
            return Err(format!("{} is a whole drive", folder.display()));
        }
        let path = HSTRING::from(folder.as_os_str());
        let access = EXPLICIT_ACCESS_W {
            grfAccessPermissions: FILE_ALL_ACCESS.0,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: PWSTR(user_sid(&self.user).0.cast()),
            },
        };
        let mut old: *mut ACL = std::ptr::null_mut();
        let mut new: *mut ACL = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `old` points into `descriptor`; both blocks Windows gives are
        // freed after the last use. The SID lives as long as `self`.
        unsafe {
            win32(GetNamedSecurityInfoW(
                &path,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut old),
                None,
                &mut descriptor,
            ))
            .map_err(fail)?;
            let _descriptor = Local(descriptor.0);
            win32(SetEntriesInAclW(Some(&[access]), Some(old), &mut new)).map_err(fail)?;
            let _new = Local(new.cast());
            win32(SetNamedSecurityInfoW(
                &path,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                PSID::default(),
                PSID::default(),
                Some(new),
                None,
            ))
            .map_err(fail)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_admin_gets_a_plain_token_and_nobody_else_needs_one() {
        let admin = am_admin().unwrap();
        assert_eq!(plain().unwrap().is_some(), admin);
        assert_eq!(refuse_admin().is_err(), admin);
    }

    #[test]
    fn a_whole_drive_is_not_opened() {
        let plain = filtered().unwrap();
        assert!(plain.allow(Path::new("C:\\")).is_err());
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(plain.allow(dir.path()), Ok(()));
        assert!(plain.allow(&dir.path().join("missing")).is_err());
    }
}
