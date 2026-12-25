//! a page of another web site cannot change anything. Same rule as origin.rs of Push Manager.
//! Other port = other site, also on same Push. Push Manager, hacks and curl send neither header: they pass.

/// true: refuse. GET, HEAD and OPTIONS always pass, so a route that acts must refuse those three.
pub fn cross_site(
    method: &str,
    sec_fetch_site: Option<&str>,
    origin: Option<&str>,
    host: &str,
) -> bool {
    if matches!(method, "GET" | "HEAD" | "OPTIONS") {
        return false;
    }
    match sec_fetch_site.unwrap_or("") {
        "" => {} // old browser, or address without https: Origin decides
        "same-origin" | "none" => return false,
        _ => return true,
    }
    let origin = origin.unwrap_or("");
    let same =
        |(scheme, site): (&str, &str)| !scheme.is_empty() && !host.is_empty() && site == host;
    !origin.is_empty() && !origin.split_once("://").is_some_and(same)
}

#[cfg(test)]
mod tests {
    use super::cross_site;

    const HOST: &str = "push.local:7701";

    // origin_test.go of both programs
    #[test]
    fn other_sites_are_refused() {
        for method in ["POST", "PUT", "DELETE", "PATCH", "get"] {
            for (name, site, origin) in [
                ("foreign", None, Some("https://evil.example")),
                (
                    "foreign, header",
                    Some("cross-site"),
                    Some("https://evil.example"),
                ),
                ("only the header", Some("cross-site"), None),
                ("sandboxed", None, Some("null")),
                ("other port", None, Some("http://push.local:7702")),
                ("no port", None, Some("http://push.local")),
                (
                    "hack's page",
                    Some("same-site"),
                    Some("http://push.local:7711"),
                ),
                (
                    "header counts more",
                    Some("cross-site"),
                    Some("http://push.local:7701"),
                ),
                ("unknown header", Some("tomorrow"), None),
                (
                    "host in the wrong place",
                    None,
                    Some("http://evil.example/push.local:7701"),
                ),
                (
                    "host as a name",
                    None,
                    Some("http://push.local:7701@evil.example"),
                ),
                (
                    "longer host",
                    None,
                    Some("http://push.local:7701.evil.example"),
                ),
                ("no scheme", None, Some("push.local:7701")),
                ("empty scheme", None, Some("://push.local:7701")),
            ] {
                assert!(cross_site(method, site, origin, HOST), "{method} {name}");
            }
        }
        assert!(cross_site("POST", None, Some("null"), ""), "no Host header");
        assert!(
            cross_site("POST", None, Some("http://"), ""),
            "no Host header"
        );
    }

    #[test]
    fn own_page_and_programs_pass() {
        for (host, site, origin) in [
            (HOST, None, Some("http://push.local:7701")),
            (HOST, Some("same-origin"), Some("http://push.local:7701")),
            (HOST, Some("none"), None),
            ("192.168.1.20:7702", None, Some("http://192.168.1.20:7702")),
            ("[fe80::1]:7702", None, Some("http://[fe80::1]:7702")),
            (HOST, None, None), // Push Manager, hack, curl
            (HOST, Some(""), Some("")),
            ("", None, None),
        ] {
            assert!(
                !cross_site("POST", site, origin, host),
                "{host} {site:?} {origin:?}"
            );
        }
    }

    #[test]
    fn reading_stays_open() {
        for method in ["GET", "HEAD", "OPTIONS"] {
            assert!(!cross_site(
                method,
                Some("cross-site"),
                Some("https://evil.example"),
                HOST
            ));
        }
    }
}
