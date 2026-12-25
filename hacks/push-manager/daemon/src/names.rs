//! May a browser use this name for the Push? A foreign site can point its own name at our address (DNS
//! rebinding). For browser it is then same site as we. It cannot take an address or a name of a home network.
//! Push Catalog builds this file too.

/// Endings that no web site can have.
const HOME: [&str; 10] = [
    "local",
    "localhost",
    "localdomain",
    "lan",
    "home",
    "internal",
    "intranet",
    "private",
    "home.arpa",
    "fritz.box", // belongs to the maker of the router
];

/// For the page: `port` is ours.
pub fn refusal(port: &str) -> String {
    format!(
        "This address is not known here. Open http://push.local{port} or the IP address of your Push."
    )
}

/// ":7701" of host:port, or "".
pub fn port(host: &str) -> &str {
    let from = host.rfind(':').filter(|at| {
        let port = &host[at + 1..];
        !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
    });
    from.map_or("", |at| &host[at..])
}

/// true: refuse. Programs (hacks, curl) pass: only a browser can be led here by a foreign page.
pub fn foreign_name(user_agent: &str, host: &str) -> bool {
    user_agent.starts_with("Mozilla/") && !at_home(host)
}

fn at_home(host: &str) -> bool {
    let name = host.strip_suffix(port(host)).unwrap_or(host);
    if let Some(six) = name.strip_prefix('[') {
        let six = six.strip_suffix(']').unwrap_or_default();
        return six.parse::<std::net::Ipv6Addr>().is_ok();
    }
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    !name.contains('.')
        || name.parse::<std::net::Ipv4Addr>().is_ok()
        || HOME.iter().any(|end| {
            name.strip_suffix(end)
                .is_some_and(|front| front.ends_with('.'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BROWSER: &str = "Mozilla/5.0 (iPhone)";

    #[test]
    fn names_of_a_home_network_pass() {
        for host in [
            "push.local:7701",
            "PUSH.LOCAL.:7701",
            "push",
            "push:7702",
            "localhost:7701",
            "192.168.1.20:7701",
            "10.0.0.1",
            "[fe80::1]:7701",
            "[::1]",
            "push.fritz.box:7701",
            "push.home.arpa",
            "push.lan:7701",
            "",
        ] {
            assert!(!foreign_name(BROWSER, host), "{host}");
        }
    }

    #[test]
    fn names_of_web_sites_do_not() {
        for host in [
            "evil.example:7701",
            "push.local.evil.example:7701",
            "push.evil.com",
            "evillocal.com",
            "xfritz.box",
            "192.168.1.20.evil.com:7701",
            "192.168.1.20.nip.io",
            "[evil.example]:7701",
            "[::1",
            "evil.example:x",
        ] {
            assert!(foreign_name(BROWSER, host), "{host}");
            assert!(!foreign_name("Go-http-client/1.1", host), "{host}");
            assert!(!foreign_name("", host), "{host}");
        }
    }

    #[test]
    fn says_where_to_go() {
        assert!(refusal(port("evil.example:7702")).contains("http://push.local:7702 or"));
        assert!(refusal(port("evil.example")).contains("http://push.local or"));
    }
}
