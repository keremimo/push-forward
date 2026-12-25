//! Addresses and texts of a page, between the plugin and the browser.

const SCRIPT: &str = include_str!("page.js");
/// All that is ours has it in front. Push Manager has /__push/enter.
pub const OURS: &str = "/__push/";
/// Then "https/host/path": a second place that the plugin serves.
const OTHER: &str = "/__push/at/";

/// "https://a.b/c?d" in "https://a.b" and "/c?d". None: no address with a host, or a file.
pub fn split(address: &str) -> Option<(&str, &str)> {
    let start = address.find("://")? + 3;
    let end = address[start..]
        .find(['/', '?', '#'])
        .map_or(address.len(), |at| start + at);
    Some(address.split_at(end))
}

/// What a browser asks us for, without #. "" becomes "/".
pub fn path(address: &str) -> String {
    let path = split(address).map_or("/", |(_, path)| path);
    let path = path.split('#').next().unwrap_or_default();
    match path.starts_with('/') {
        true => path.to_owned(),
        false => format!("/{path}"),
    }
}

/// The plugin's address for a path that the browser asks for. `origin`: of the page.
pub fn address(origin: &str, path: &str) -> String {
    let other = path.strip_prefix(OTHER).and_then(|p| p.split_once('/'));
    match other {
        Some((scheme, rest)) => format!("{scheme}://{rest}"),
        None => format!("{origin}{path}"),
    }
}

/// `*` and `?`, as in AddWebResourceRequestedFilter.
pub fn matches(filter: &str, address: &str) -> bool {
    let (filter, text) = (filter.as_bytes(), address.as_bytes());
    let (mut f, mut t, mut back) = (0, 0, None);
    while t < text.len() {
        match filter.get(f) {
            Some(b'*') => {
                back = Some((f + 1, t));
                f += 1;
            }
            Some(&c) if c == b'?' || c.eq_ignore_ascii_case(&text[t]) => (f, t) = (f + 1, t + 1),
            _ => match back {
                Some((after, from)) => {
                    back = Some((after, from + 1));
                    (f, t) = (after, from + 1);
                }
                None => return false,
            },
        }
    }
    filter[f..].iter().all(|&c| c == b'*')
}

pub fn unescaped(path: &str) -> String {
    let (bytes, mut out, mut at) = (path.as_bytes(), Vec::new(), 0);
    while at < bytes.len() {
        let hex = path
            .get(at + 1..at + 3)
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex.filter(|_| bytes[at] == b'%') {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parts of a path below a folder. None: it would leave the folder.
pub fn below(path: &str) -> Option<Vec<String>> {
    let path = unescaped(path.split(['?', '#']).next().unwrap_or_default());
    let parts = path
        .split(['/', '\\'])
        .filter(|p| !p.is_empty() && *p != ".");
    parts
        .map(|p| (p != ".." && !p.contains([':', '\0'])).then(|| p.to_owned()))
        .collect()
}

pub fn kind(name: &str) -> &'static str {
    let end = name.rsplit('.').next().unwrap_or_default();
    match &*end.to_ascii_lowercase() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" => "text/plain; charset=utf-8",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/// Text in quotes, for JSON and JavaScript.
pub fn quoted(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            // the last two end a line in old JavaScript, and < could end our script
            '\0'..='\x1f' | '<' | '\u{2028}' | '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Runs before all scripts of the page. `first`: those that the plugin wants there. `others`: more
/// places that it serves.
pub fn script(document: u64, origin: &str, others: &[String], first: &[String]) -> String {
    let others: Vec<_> = others.iter().map(|o| quoted(o)).collect();
    let mut text = SCRIPT
        .replace("$DOCUMENT", &document.to_string())
        .replace("$ORIGIN", &quoted(origin))
        .replace("$OTHERS", &format!("[{}]", others.join(",")));
    for one in first {
        // each on its own: a bad one does not stop the others
        text.push_str(&format!("\n__pushRun({});", quoted(one)));
    }
    text.push_str("\ndelete window.__pushRun;\n");
    text
}

fn place(html: &[u8]) -> usize {
    let head = &html[..html.len().min(64 << 10)];
    let find = |tag: &[u8]| {
        let at = head.windows(tag.len() + 1).position(|w| {
            w[..tag.len()].eq_ignore_ascii_case(tag)
                && matches!(w[tag.len()], b' ' | b'>' | b'\n' | b'\r' | b'\t')
        })?;
        let end = head[at..].iter().position(|&b| b == b'>')?;
        Some(at + end + 1)
    };
    let mark = usize::from(html.starts_with(b"\xef\xbb\xbf")) * 3;
    let found = find(b"<head").or_else(|| find(b"<html"));
    found.or_else(|| find(b"<!doctype")).unwrap_or(mark)
}

/// The page with our script in front.
pub fn with_script(mut html: Vec<u8>, document: u64) -> Vec<u8> {
    let tag = format!("<script src=\"{OURS}page.js?{document}\"></script>");
    let at = place(&html);
    html.splice(at..at, tag.into_bytes());
    html
}

/// Addresses in a text that begin with the page's own origin: the browser has another one.
pub fn relative(text: Vec<u8>, origin: &str) -> Vec<u8> {
    let long = format!("{origin}/").into_bytes();
    if origin.len() < 8 || !text.windows(long.len()).any(|w| w == long) {
        return text;
    }
    let (mut out, mut at) = (Vec::with_capacity(text.len()), 0);
    while at < text.len() {
        if text[at..].starts_with(&long) {
            out.push(b'/');
            at += long.len();
        } else {
            out.push(text[at]);
            at += 1;
        }
    }
    out
}

/// What the page sends: "KIND ID SIZE\n" and SIZE bytes, many of them.
#[derive(Debug, PartialEq)]
pub enum Said {
    Json(String),
    Text(String),
    /// Of ExecuteScript with this number.
    Result(u64, String),
    /// Its elements are there.
    Ready,
    Loaded,
}

pub fn said(mut body: &[u8]) -> Vec<Said> {
    let mut all = Vec::new();
    while let Some(end) = body.iter().position(|&b| b == b'\n') {
        let head = String::from_utf8_lossy(&body[..end]).into_owned();
        body = &body[end + 1..];
        let mut words = head.split(' ');
        let (Some(kind), Some(id), Some(size)) = (words.next(), words.next(), words.next()) else {
            break;
        };
        let (Ok(id), Ok(size)) = (id.parse(), size.parse::<usize>()) else {
            break;
        };
        let Some((text, rest)) = body.split_at_checked(size) else {
            break;
        };
        body = rest;
        let text = String::from_utf8_lossy(text).into_owned();
        all.push(match kind {
            "json" => Said::Json(text),
            "text" => Said::Text(text),
            "result" => Said::Result(id, text),
            "ready" => Said::Ready,
            "loaded" => Said::Loaded,
            _ => break,
        });
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(path("https://a.b/c/d?e#f"), "/c/d?e");
        assert_eq!(path("https://a.b"), "/");
        assert_eq!(path("https://a.b?x"), "/?x");
        assert_eq!(path("file:///C:/x/y.html"), "/C:/x/y.html");
        assert_eq!(split("file:///C:/x").unwrap().0, "file://");
        assert_eq!(address("https://a.b", "/c?d"), "https://a.b/c?d");
        assert_eq!(
            address("https://a.b", "/__push/at/http/x.y/z"),
            "http://x.y/z"
        );
    }

    #[test]
    fn filters() {
        for (filter, address) in [
            ("*", "https://a.b/"),
            ("https://a.b/*", "https://a.b/x/y"),
            ("https://A.b/*", "https://a.b/"),
            ("*://a.?/*.js", "https://a.b/x.js.js"),
        ] {
            assert!(matches(filter, address), "{filter} {address}");
        }
        for (filter, address) in [
            ("", "x"),
            ("https://a.b/*", "https://a.c/"),
            ("*.js", "x.css"),
        ] {
            assert!(!matches(filter, address), "{filter} {address}");
        }
    }

    #[test]
    fn a_path_stays_in_its_folder() {
        assert_eq!(below("/a%20b/./c.js?x").unwrap(), ["a b", "c.js"]);
        for bad in [
            "/../x",
            "/a/..%2fx",
            "/a%5c..%5cx",
            "/C:/x",
            "/x:stream",
            "/a%00",
        ] {
            assert_eq!(below(bad), None, "{bad}");
        }
    }

    #[test]
    fn our_script_comes_first() {
        let with = |html: &str| String::from_utf8(with_script(html.into(), 7)).unwrap();
        let tag = "<script src=\"/__push/page.js?7\"></script>";
        for (html, before) in [
            (
                "<!doctype html><HEAD lang=x><script>",
                "<!doctype html><HEAD lang=x>",
            ),
            ("<!doctype html><html>\n<header>", "<!doctype html><html>"),
            ("<!DOCTYPE html><p>", "<!DOCTYPE html>"),
            ("<p>", ""),
            ("", ""),
        ] {
            assert_eq!(
                with(html),
                format!("{before}{tag}{}", &html[before.len()..])
            );
        }
    }

    #[test]
    fn its_own_addresses() {
        let text = b"a url(https://a.b/x.png) https://a.bc/ https://a.b/".to_vec();
        let new = relative(text, "https://a.b");
        assert_eq!(new, b"a url(/x.png) https://a.bc/ /");
    }

    #[test]
    fn texts_for_javascript() {
        assert_eq!(
            quoted("a\"\\\n</script>ü"),
            "\"a\\\"\\\\\\u000a\\u003c/script>ü\""
        );
        let text = script(3, "https://a.b", &["https://c.d".into()], &["x()".into()]);
        for left in ["$DOCUMENT", "$ORIGIN", "$OTHERS"] {
            assert!(!text.contains(left), "{left}");
        }
        assert!(text.contains("__pushRun(\"x()\");"));
    }

    #[test]
    fn hears_the_page() {
        let body = "json 0 7\n{\"a\":1}text 0 3\na\nbready 0 0\nresult 12 2\n\"\"";
        let all = [
            Said::Json("{\"a\":1}".into()),
            Said::Text("a\nb".into()),
            Said::Ready,
            Said::Result(12, "\"\"".into()),
        ];
        assert_eq!(said(body.as_bytes()), all);
        for bad in [
            "",
            "json",
            "json 0 9\nshort",
            "json x 1\na",
            "other 0 0\n",
            "json 0 1",
        ] {
            assert_eq!(said(bad.as_bytes()), [], "{bad}");
        }
    }
}
