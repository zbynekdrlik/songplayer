//! The command line: `--name <shown name> --server <host:port>`.

/// Where the stream goes when `--server` is not given.
pub const DEFAULT_SERVER: &str = "127.0.0.1:8920";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    /// The name in the sender's list ("SongPlayer SNV").
    pub name: String,
    /// SongPlayer's `host:port`.
    pub server: String,
}

/// Parse the arguments after the program's own name.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let (mut name, mut server) = (None, None);
    let mut args = args.into_iter();
    while let Some(key) = args.next() {
        let slot = match key.as_str() {
            "--name" => &mut name,
            "--server" => &mut server,
            other => return Err(format!("unknown argument {other:?}")),
        };
        let value = args.next().unwrap_or_default();
        if value.trim().is_empty() {
            return Err(format!("{key} needs a value"));
        }
        *slot = Some(value.trim().to_string());
    }
    Ok(Args {
        name: name.ok_or("--name is missing")?,
        server: server.unwrap_or_else(|| DEFAULT_SERVER.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Args, String> {
        parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn a_name_alone_goes_to_this_pcs_songplayer() {
        let a = p(&["--name", " SongPlayer SNV "]).unwrap();
        assert_eq!(a.name, "SongPlayer SNV");
        assert_eq!(a.server, "127.0.0.1:8920");
    }

    #[test]
    fn a_server_on_the_lan_is_taken() {
        let a = p(&["--server", "10.0.0.1:8920", "--name", "x"]).unwrap();
        assert_eq!(a.server, "10.0.0.1:8920");
    }

    #[test]
    fn a_wrong_line_says_what_is_wrong() {
        assert_eq!(p(&[]).unwrap_err(), "--name is missing");
        assert_eq!(p(&["--name"]).unwrap_err(), "--name needs a value");
        assert_eq!(p(&["--name", " "]).unwrap_err(), "--name needs a value");
        assert_eq!(
            p(&["--nam", "x"]).unwrap_err(),
            "unknown argument \"--nam\""
        );
    }
}
