//! What a process of the browser is.

use serde::{Deserialize, Serialize};

/// One process of the contained tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    /// `browser`, `renderer`, `gpu-process`, or a utility's own name.
    pub role: String,
    pub priority: String,
    /// `untrusted`, `low`, `medium`, `high`, `system`.
    pub integrity: String,
    /// The token has restricting SIDs (Chromium's sandbox sets them).
    pub restricted: bool,
    /// The token has admin rights.
    pub elevated: bool,
}

/// `browser`, `renderer`, `gpu-process`, `crashpad-handler`, or a utility
/// process by its service (`network.mojom.NetworkService`).
pub fn role_of(command_line: &str) -> String {
    let value = |name: &str| {
        let at = command_line.find(name)? + name.len();
        let rest = &command_line[at..];
        let end = rest.find([' ', '"']).unwrap_or(rest.len());
        Some(rest[..end].to_string())
    };
    match value("--type=") {
        None => "browser".to_string(),
        Some(kind) if kind == "utility" => value("--utility-sub-type=").unwrap_or(kind),
        Some(kind) => kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_named_by_its_type() {
        let exe = "\"C:\\x y\\sp-web-host.exe\"";
        assert_eq!(role_of(&format!("{exe} --a=b")), "browser");
        assert_eq!(
            role_of(&format!("{exe} --type=renderer --lang=sk")),
            "renderer"
        );
        assert_eq!(role_of(&format!("{exe} --type=gpu-process")), "gpu-process");
        assert_eq!(
            role_of(&format!(
                "{exe} --type=utility --utility-sub-type=network.mojom.NetworkService --x"
            )),
            "network.mojom.NetworkService"
        );
        assert_eq!(role_of(&format!("{exe} --type=utility")), "utility");
        assert_eq!(
            role_of(&format!("{exe} --type=renderer --utility-sub-type=x")),
            "renderer"
        );
    }
}
