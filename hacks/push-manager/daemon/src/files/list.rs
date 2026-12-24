//! GET /api/list?path=<folder>

use super::drives::find_on;
use super::place::{Folder, Kind, failed, fault, missed};
use super::{Files, Query, json, text, wrong};
use crate::web::Refused;
use axum::extract::Request;
use axum::response::Response;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;

pub async fn list(files: Arc<Files>, request: Request) -> Result<Response, Refused> {
    let query = Query::new(request.uri().query());
    let first = files.app.hello.roots.first().map(|r| r.into());
    let path: OsString = query
        .path()
        .or(first)
        .ok_or_else(|| wrong("no allowed roots configured"))?;
    let advanced = query.advanced();
    let mut names = files.roots.drives(&path);
    let drives = files.drives.clone();
    find_on(&drives, &mut names, move || {
        let asked = files.roots.ask(&path, advanced)?;
        let place = asked.to_read()?;
        place.want_folder()?;
        let found = place.look().map_err(|e| fault(&place.name, e))?;
        if super::place::kind(&found) != Kind::Folder {
            let path = path.to_string_lossy();
            return Err(failed(format!("not a directory: {path}")));
        }
        let folder = place
            .folder
            .open(&place.name)
            .map_err(|e| missed(&place.name, e))?;
        let hidden = advanced || files.app.hello.show_hidden;
        let is_media = asked.is_media();
        let left_out = |name: &OsStr| {
            let name = name.as_bytes();
            !hidden && name.starts_with(b".") || is_media && name.starts_with(b"swap")
        };
        Ok(json(entries(&folder, asked.path(), left_out)?))
    })
    .await
}

/// What the answer needs of one name. Many small texts of their own cost more than all else here:
/// musl gets memory for them from the kernel, and gives it back, for each request again.
struct Entry {
    folder: bool,
    lower: Range<usize>, // to sort
    name: Range<usize>,
    size: i64,
    time: (i64, u32),
}

fn entries(
    folder: &Folder,
    path: &Path,
    left_out: impl Fn(&OsStr) -> bool,
) -> Result<Vec<u8>, Refused> {
    let mut texts = Vec::new(); // of all: small letters, then the name as it is
    let mut all = Vec::new();
    let read = folder.each(|name, kind| {
        if left_out(name) {
            return;
        }
        let Ok(found) = folder.look(name) else {
            return; // just gone
        };
        let start = texts.len();
        lower(name.as_bytes(), &mut texts);
        let middle = texts.len();
        texts.extend_from_slice(name.as_bytes());
        all.push(Entry {
            folder: kind == Kind::Folder,
            lower: start..middle,
            name: middle..texts.len(),
            size: found.st_size,
            time: (found.st_mtime, found.st_mtime_nsec as u32),
        });
    });
    read.map_err(|e| fault(path.as_os_str(), e))?;
    let of = |at: &Range<usize>| &texts[at.clone()];
    // folders first. Equal ones: in order of their bytes
    all.sort_unstable_by(|a, b| {
        let folders = b.folder.cmp(&a.folder);
        folders
            .then_with(|| of(&a.lower).cmp(of(&b.lower)))
            .then_with(|| of(&a.name).cmp(of(&b.name)))
    });

    let mut before = Vec::new(); // of each path, "/" at its end
    quoted(path.join("").as_os_str().as_bytes(), &mut before);
    // all but the names has at most 150 bytes. Most names have nothing to escape
    let mut out = Vec::with_capacity(all.len() * (150 + before.len()) + 2 * texts.len() + 3);
    out.push(b'[');
    for (n, e) in all.iter().enumerate() {
        out.extend_from_slice(if n == 0 {
            b"{\"name\":\""
        } else {
            b",{\"name\":\""
        });
        let start = out.len();
        quoted(of(&e.name), &mut out);
        let name = start..out.len();
        out.extend_from_slice(b"\",\"path\":\"");
        out.extend_from_slice(&before);
        out.extend_from_within(name);
        out.extend_from_slice(match e.folder {
            true => b"\",\"is_dir\":true,\"size\":",
            false => b"\",\"is_dir\":false,\"size\":",
        });
        let _ = write!(out, "{}", e.size);
        out.extend_from_slice(b",\"mod_time\":\"");
        time(e.time.0, e.time.1, &mut out);
        out.push(b'"');
        let lower = of(&e.lower);
        if let Some(n) = lower.iter().rposition(|b| *b == b'.').filter(|_| !e.folder) {
            out.extend_from_slice(b",\"extension\":\"");
            quoted(&lower[n..], &mut out);
            out.push(b'"');
        }
        out.push(b'}');
    }
    out.push(b']');
    Ok(out)
}

/// As in a JSON text, without the quotes around it.
fn quoted(bytes: &[u8], out: &mut Vec<u8>) {
    let plain = |b: &u8| matches!(b, b' '..=b'~') && !matches!(b, b'"' | b'\\');
    if bytes.iter().all(plain) {
        return out.extend_from_slice(bytes);
    }
    let all = serde_json::Value::from(text(bytes)).to_string();
    out.extend_from_slice(&all.as_bytes()[1..all.len() - 1]);
}

/// Letter by letter, as Go: never longer.
fn lower(name: &[u8], out: &mut Vec<u8>) {
    let start = out.len();
    if name.is_ascii() {
        out.extend_from_slice(name);
        return out[start..].make_ascii_lowercase();
    }
    let small = |c: char| c.to_lowercase().next().unwrap_or(c);
    for c in text(name).chars().map(small) {
        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    }
}

/// 2026-12-23T07:08:09.5Z
fn time(secs: i64, nanos: u32, out: &mut Vec<u8>) {
    // year starts in March: leap day is its last. 719468: days from 0000-03-01 to 1970-01-01
    let days = secs.div_euclid(86400) + 719_468;
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097)); // 400 years
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = era * 400 + year + next;
    let secs = secs.rem_euclid(86400);
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let _ = write!(out, "{year:04}"); // can have more
    for (before, n) in [(b'-', month), (b'-', day), (b'T', h), (b':', m), (b':', s)] {
        out.extend_from_slice(&[before, b'0' + (n / 10) as u8, b'0' + (n % 10) as u8]);
    }
    if nanos > 0 {
        let _ = write!(out, ".{nanos:09}");
        while out.ends_with(b"0") {
            out.pop();
        }
    }
    out.push(b'Z');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_small_letters() {
        for (secs, nanos, want) in [
            (0, 0, "1970-01-01T00:00:00Z"),
            (-1, 1, "1969-12-31T23:59:59.000000001Z"),
            (951_782_400, 500_000_000, "2000-02-29T00:00:00.5Z"),
            (1_798_009_689, 120, "2026-12-23T07:08:09.00000012Z"),
        ] {
            let mut out = Vec::new();
            time(secs, nanos, &mut out);
            assert_eq!(text(&out), want);
        }
        for (name, want) in [("ÄB İΣ.WAV", "äb iσ.wav"), ("A Z[.WAV", "a z[.wav")] {
            let mut out = b"BEFORE".to_vec();
            lower(name.as_bytes(), &mut out);
            assert_eq!(text(&out), format!("BEFORE{want}"));
        }
    }

    /// The short way for plain names gives what serde_json gives.
    #[test]
    fn names_are_quoted() {
        let mut names: Vec<Vec<u8>> = (0..=255).map(|b| vec![b'a', b, b'z']).collect();
        names.extend([vec![], "ä \u{2028}😀".into(), b"\xff\xc3".into()]);
        for name in names {
            let mut out = b"[\"".to_vec();
            quoted(&name, &mut out);
            out.extend_from_slice(b"\"]");
            let want = serde_json::json!([text(&name)]);
            assert_eq!(text(&out), want.to_string());
        }
    }
}
