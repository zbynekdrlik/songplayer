//! The command line.

use std::path::PathBuf;

use crate::net::Subnet;

pub const USAGE: &str = "usage: sp_program_recorder --source <NDI name> --url <a.b.c.d:port> \
--seconds <1-60> --max-seconds <n> --out <file.mkv> [--off-subnet <a.b.c.d/bits>]";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    /// The source's full NDI name, `"RESOLUME-SNV (SP-program)"`.
    pub source: String,
    /// Where it is listed. With an address NDI needs no search.
    pub url: String,
    /// Length of the recorded axis.
    pub seconds: u32,
    /// The process ends within this, whatever happens.
    pub max_seconds: u32,
    pub out: PathBuf,
    /// The network NDI must never be on.
    pub off_subnet: Option<Subnet>,
}

impl Args {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut args = args.into_iter();
        let (mut source, mut url, mut out) = (None, None, None);
        let (mut seconds, mut max_seconds, mut off_subnet) = (None, None, None);
        while let Some(name) = args.next() {
            let value = args.next().ok_or(format!("{name} needs a value"))?;
            match name.as_str() {
                "--source" => source = Some(value),
                "--url" => url = Some(value),
                "--out" => out = Some(PathBuf::from(value)),
                "--seconds" => seconds = Some(count(&name, &value)?),
                "--max-seconds" => max_seconds = Some(count(&name, &value)?),
                "--off-subnet" => off_subnet = Some(value.parse()?),
                _ => return Err(format!("unknown option {name}")),
            }
        }
        let args = Self {
            source: source.ok_or("--source is missing")?,
            url: url.ok_or("--url is missing")?,
            seconds: seconds.ok_or("--seconds is missing")?,
            max_seconds: max_seconds.ok_or("--max-seconds is missing")?,
            out: out.ok_or("--out is missing")?,
            off_subnet,
        };
        // The take is held in memory: about 3.5 MB a second.
        if args.seconds > 60 {
            return Err(format!("--seconds {} is over 60", args.seconds));
        }
        Ok(args)
    }
}

fn count(name: &str, value: &str) -> Result<u32, String> {
    let n = value.parse().ok().filter(|&n: &u32| n > 0);
    n.ok_or_else(|| format!("{name} {value:?} is no positive whole number"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = "--source|PC (SP-program)|--url|10.0.0.1:5961|--seconds|20|\
                        --max-seconds|50|--out|C:\\t.mkv|--off-subnet|10.77.7.0/24";

    fn parse(line: &str) -> Result<Args, String> {
        Args::parse(line.split('|').map(String::from))
    }

    #[test]
    fn a_full_line_is_read() {
        assert_eq!(
            parse(FULL).unwrap(),
            Args {
                source: "PC (SP-program)".into(),
                url: "10.0.0.1:5961".into(),
                seconds: 20,
                max_seconds: 50,
                out: "C:\\t.mkv".into(),
                off_subnet: Some("10.77.7.0/24".parse().unwrap()),
            }
        );
        let without = FULL.replace("|--off-subnet|10.77.7.0/24", "");
        assert_eq!(parse(&without).unwrap().off_subnet, None);
    }

    #[test]
    fn a_missing_option_is_named() {
        for name in ["--source", "--url", "--seconds", "--max-seconds", "--out"] {
            let mut words: Vec<_> = FULL.split('|').collect();
            let at = words.iter().position(|&w| w == name).unwrap();
            words.drain(at..at + 2);
            assert_eq!(
                parse(&words.join("|")).unwrap_err(),
                format!("{name} is missing")
            );
        }
    }

    #[test]
    fn a_wrong_value_is_named() {
        let with = |from: &str, to: &str| parse(&FULL.replace(from, to)).unwrap_err();
        assert!(with("|20|", "|0|").contains("--seconds \"0\""));
        assert!(with("|50|", "|x|").contains("--max-seconds \"x\""));
        assert_eq!(with("|20|", "|61|"), "--seconds 61 is over 60");
        assert!(parse(&FULL.replace("|20|", "|60|")).is_ok());
        assert_eq!(with("--url", "--address"), "unknown option --address");
        assert!(with("10.77.7.0/24", "10.77.7.0").contains("is no IPv4 subnet"));
        assert_eq!(parse("--source").unwrap_err(), "--source needs a value");
    }
}
