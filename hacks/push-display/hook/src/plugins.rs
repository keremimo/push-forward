//! Add Device shows Plugins: Python's own logging/__init__.py gets plugins.py at its end.
//! that script sets one value while Push3 runs. no file and no code of Ableton changes.
#![forbid(unsafe_code)]

use std::ffi::CString;

const SCRIPT: &str = include_str!("plugins.py");

/// first Python file that Push3 reads as source, long before its browser code. matched as path end.
const LOGGING_FILE: &[u8] = b"/cpython/Lib/logging/__init__.py";
const BROWSER_FILE: &[u8] = b"/products/push3/python/Push2/browser_component.pyc";

/// real one: 80 KB.
pub const LOGGING_MAX: usize = 1024 * 1024;

pub fn is_logging_file(path: &[u8]) -> bool {
    path.ends_with(LOGGING_FILE)
}

pub fn is_browser_file(path: &[u8]) -> bool {
    path.ends_with(BROWSER_FILE)
}

/// where Python would keep a compiled copy: the file's folder (makes __pycache__), or __pycache__.
pub fn cache_folders(path: &[u8]) -> Option<[CString; 2]> {
    let folder = path.strip_suffix(b"/__init__.py")?;
    Some([
        CString::new(folder).ok()?,
        CString::new([folder, b"/__pycache__"].concat()).ok()?,
    ])
}

/// real file, line end, script. None: empty, too large, no memory.
pub fn with_script(real: &[u8]) -> Option<Vec<u8>> {
    if real.is_empty() || real.len() > LOGGING_MAX {
        return None;
    }
    let mut all = Vec::new();
    all.try_reserve_exact(real.len() + 1 + SCRIPT.len()).ok()?; // no memory: no abort
    all.extend_from_slice(real);
    all.push(b'\n');
    all.extend_from_slice(SCRIPT.as_bytes());
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert!(is_logging_file(
            b"/opt/push3/third-party/python3/dist/cpython/Lib/logging/__init__.py"
        ));
        assert!(is_logging_file(LOGGING_FILE));
        for other in [
            &b"/opt/push3/third-party/python3/dist/cpython/Lib/logging/handlers.py"[..],
            b"/opt/push3/third-party/python3/dist/cpython/Lib/json/__init__.py",
            b"/opt/push3/third-party/python3/dist/cpython/Lib/logging/__init__.pyc",
            b"/x/python3.11/logging/__init__.py",
            b"/x/notcpython/Lib/logging/__init__.py",
            b"cpython/Lib/logging/__init__.py",
            b"x",
            b"",
        ] {
            assert!(!is_logging_file(other), "{}", other.escape_ascii());
        }
        assert!(is_browser_file(
            b"/opt/push3/products/push3/python/Push2/browser_component.pyc"
        ));
        assert!(!is_browser_file(
            b"/opt/push3/products/push3/python/Push2/browser_item.pyc"
        ));
    }

    #[test]
    fn folders() {
        assert_eq!(
            cache_folders(b"/a/cpython/Lib/logging/__init__.py"),
            Some([
                c"/a/cpython/Lib/logging".into(),
                c"/a/cpython/Lib/logging/__pycache__".into()
            ])
        );
        assert_eq!(cache_folders(b"/a/b.py"), None);
        assert_eq!(cache_folders(b""), None);
    }

    #[test]
    fn script_at_the_end() {
        for real in [&b"import sys\n"[..], b"no line end", b"\n"] {
            let all = with_script(real).unwrap();
            assert_eq!(all, [real, b"\n", SCRIPT.as_bytes()].concat());
        }
        assert!(with_script(b"").is_none());
        assert!(with_script(&vec![b'\n'; LOGGING_MAX]).is_some());
        assert!(with_script(&vec![b'\n'; LOGGING_MAX + 1]).is_none());
    }

    #[test]
    fn script_fits_any_file() {
        assert!(SCRIPT.is_ascii(), "real file may name another encoding");
        assert!(!SCRIPT.contains(['\r', '\t', '\0']));
        assert!(!SCRIPT.contains("\"\"\"") && !SCRIPT.contains("'''")); // would close a string of a cut file
        assert!(SCRIPT.ends_with("\ndel _push_hack_plugins\n"));
    }
}
