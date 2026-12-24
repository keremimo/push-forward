//! GET /api/list?path=<folder>

use super::drives::find_on;
use super::place::{Folder, Kind, failed, fault, missed};
use super::{Files, Query, json, text, wrong};
use crate::web::Refused;
use axum::extract::Request;
use axum::response::Response;
use std::ffi::{OsStr, OsString};
use std::fmt::Write;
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
        let left_out = |name: &OsStr| {
            let name = name.as_bytes();
            !hidden && name.starts_with(b".") || asked.is_media() && name.starts_with(b"swap")
        };
        Ok(json(entries(&folder, asked.path(), left_out)?))
    })
    .await
}

struct Entry {
    lower: String, // to sort
    folder: bool,
    json: String,
}

fn entries(
    folder: &Folder,
    path: &Path,
    left_out: impl Fn(&OsStr) -> bool,
) -> Result<String, Refused> {
    let names = folder.names().map_err(|e| fault(path.as_os_str(), e))?;
    let mut all = Vec::with_capacity(names.len());
    for (name, kind) in names {
        if left_out(&name) {
            continue;
        }
        let Ok(found) = folder.look(&name) else {
            continue; // just gone
        };
        let shown = text(name.as_bytes());
        let is_folder = kind == Kind::Folder;
        let quoted = |s: &str| serde_json::Value::from(s).to_string();
        let mut json = format!(
            r#"{{"name":{},"path":{},"is_dir":{is_folder},"size":{},"mod_time":"{}""#,
            quoted(&shown),
            quoted(&text(path.join(&name).as_os_str().as_bytes())),
            found.st_size,
            time(found.st_mtime, found.st_mtime_nsec as u32),
        );
        if let Some(n) = shown.rfind('.').filter(|_| !is_folder) {
            let _ = write!(json, r#","extension":{}"#, quoted(&lower(&shown[n..])));
        }
        json.push('}');
        all.push(Entry {
            lower: lower(&shown),
            folder: is_folder,
            json,
        });
    }
    // folders first. Names are in order of their bytes: that stays for equal ones
    all.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| a.lower.cmp(&b.lower)));
    let all: Vec<_> = all.into_iter().map(|e| e.json).collect();
    Ok(format!("[{}]", all.join(",")))
}

/// Letter by letter, as Go: never longer.
fn lower(name: &str) -> String {
    let small = |c: char| c.to_lowercase().next().unwrap_or(c);
    name.chars().map(small).collect()
}

/// 2026-12-23T07:08:09.5Z
fn time(secs: i64, nanos: u32) -> String {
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
    let mut out = format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}");
    if nanos > 0 {
        let part = format!(".{nanos:09}");
        out.push_str(part.trim_end_matches('0'));
    }
    out + "Z"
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
            assert_eq!(time(secs, nanos), want);
        }
        assert_eq!(lower("ÄB İΣ.WAV"), "äb iσ.wav");
    }
}
