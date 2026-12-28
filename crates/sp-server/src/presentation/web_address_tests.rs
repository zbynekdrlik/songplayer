//! #415: no page leads to this PC, however its address is written.

use super::*;

/// This PC is 10.0.0.9 and 2001:db8::9.
struct Fake {
    own_fails: bool,
}

const FAKE: Fake = Fake { own_fails: false };

#[async_trait::async_trait]
impl Network for Fake {
    fn own(&self) -> std::io::Result<Vec<IpAddr>> {
        if self.own_fails {
            return Err(std::io::Error::other("no adapters"));
        }
        Ok(vec![ip("10.0.0.9"), ip("2001:db8::9")])
    }

    async fn resolve(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        Ok(match host {
            "app.sli.do" => vec![ip("192.0.2.7"), ip("2001:db8::7")],
            "neighbour.example" => vec![ip("10.0.0.8")],
            "loopback.example" => vec![ip("127.0.0.1")],
            "own.example" => vec![ip("10.0.0.9")],
            "own6.example" => vec![ip("2001:db8::9")],
            "mixed.example" => vec![ip("192.0.2.7"), ip("10.0.0.9")],
            "empty.example" => vec![],
            _ => return Err(std::io::Error::other("no such name")),
        })
    }
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

async fn asked(address: &str) -> Result<String, WebPageError> {
    match check(address, &FAKE).await {
        Ok(url) => Ok(url.to_string()),
        Err(AddressError::Refused(why)) => Err(why),
        Err(e) => panic!("{address}: {e}"),
    }
}

#[tokio::test]
async fn a_web_address_elsewhere_is_taken_as_a_browser_reads_it() {
    for (typed, read) in [
        (
            "HTTPS://App.Sli.do/event/x?y=1#z",
            "https://app.sli.do/event/x?y=1#z",
        ),
        (
            "http://neighbour.example:8920",
            "http://neighbour.example:8920/",
        ),
        ("http://10.0.0.8/", "http://10.0.0.8/"),
        ("http://[2001:db8::7]/", "http://[2001:db8::7]/"),
        ("http://[64:ff9b::10.0.0.8]/", "http://[64:ff9b::a00:8]/"),
    ] {
        assert_eq!(asked(typed).await, Ok(read.to_string()), "{typed}");
    }
}

#[tokio::test]
async fn this_pc_is_refused_however_it_is_written() {
    for address in [
        "http://localhost:8920/",
        "http://LOCALHOST./",
        "http://a.localhost/",
        "http://127.0.0.1:8920/",
        "http://127.9.9.9/",
        "http://2130706433/",
        "http://0x7f.1/",
        "http://0.0.0.0/",
        "http://0.1.2.3/",
        "http://[::1]:8920/",
        "http://[::]/",
        "http://[::ffff:127.0.0.1]/",
        "http://10.0.0.9:8920/",
        "http://[::ffff:10.0.0.9]/",
        "http://[2001:db8::9]/",
        // An IPv4 address inside an IPv6 one: the old "compatible" form, a
        // NAT64 gateway's, 6to4.
        "http://[::127.0.0.1]/",
        "http://[::10.0.0.9]/",
        "http://[64:ff9b::127.0.0.1]/",
        "http://[64:ff9b::10.0.0.9]/",
        "http://[2002:7f00:1::1]/",
        "http://[2002:a00:9::1]/",
        "http://169.254.1.2/",
        "http://[fe80::5]/",
        "http://loopback.example/",
        "http://own.example/",
        "http://own.example./",
        "http://own6.example/",
        "http://mixed.example/",
    ] {
        assert_eq!(asked(address).await, Err(WebPageError::ThisPc), "{address}");
    }
}

/// The quiz of the crew runs on this PC: its address, written outright.
#[tokio::test]
async fn a_program_on_this_pc_is_taken_when_its_address_names_it() {
    for (typed, read, port) in [
        (
            "http://127.0.0.1:8777/live",
            "http://127.0.0.1:8777/live",
            8777,
        ),
        ("http://LOCALHOST:1024", "http://localhost:1024/", 1024),
        ("https://localhost:8921/", "https://localhost:8921/", 8921),
    ] {
        assert_eq!(asked(typed).await, Ok(read.to_string()), "{typed}");
        assert_eq!(local_program(&Url::parse(typed).unwrap()), Some(port));
    }
    // A service's port, none, SongPlayer's own, or another way to say it.
    for address in [
        "http://127.0.0.1/",
        "https://localhost/",
        "http://127.0.0.1:1023/",
        "http://localhost:8920/",
        "http://127.0.0.2:8777/",
        "http://localhost.:8777/",
        "http://a.localhost:8777/",
        "http://[::1]:8777/",
        "http://10.0.0.9:8777/",
        "http://loopback.example:8777/",
    ] {
        assert_eq!(asked(address).await, Err(WebPageError::ThisPc), "{address}");
        assert_eq!(local_program(&Url::parse(address).unwrap()), None);
    }
    // Elsewhere no port is a program here.
    let far = Url::parse("http://neighbour.example:8777/").unwrap();
    assert_eq!(local_program(&far), None);
}

#[tokio::test]
async fn an_address_that_cannot_be_opened_is_refused() {
    for (address, why) in [
        ("file:///c:/x", WebPageError::Scheme),
        ("ftp://app.sli.do/", WebPageError::Scheme),
        ("a.sk", WebPageError::Address),
        ("http://", WebPageError::Address),
        ("http://a b/", WebPageError::Address),
        ("http://gone.example/", WebPageError::NotFound),
        ("http://empty.example/", WebPageError::NotFound),
    ] {
        assert_eq!(asked(address).await, Err(why), "{address}");
    }
}

/// Unknown own addresses let nothing through.
#[tokio::test]
async fn unreadable_own_addresses_refuse_every_page() {
    let network = Fake { own_fails: true };
    let got = check("http://10.0.0.8/", &network).await;
    assert!(matches!(got, Err(AddressError::Own(_))), "{got:?}");
}

/// The system's own reader: this PC has its loopback at least, and
/// `localhost` resolves to one.
#[tokio::test]
async fn the_system_reads_its_adapters_and_names() {
    assert!(System.own().unwrap().contains(&ip("127.0.0.1")));
    let found = System.resolve("localhost").await.unwrap();
    assert!(!found.is_empty() && found.iter().all(|ip| ip.is_loopback()));
}
