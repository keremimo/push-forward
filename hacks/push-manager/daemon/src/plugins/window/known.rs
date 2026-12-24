//! Browsers that have had a right PIN: they open windows without one. Each has a secret in a cookie,
//! the Push has only its hash. What we cannot read counts as nobody: then the PIN is asked.

use super::{random, same};
use crate::log;
use crate::plugins::disk::{hex, read, top};
use crate::plugins::store::Store;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// In the folder of the state file.
const FILE: &str = "window-browsers.json";
const COOKIE: &str = "window_browser";
/// Not used for so long: forgotten.
const AGE: Duration = Duration::from_secs(90 * 24 * 3600);
const MOST: usize = 20;

/// One changes the file at a time.
static FILE_LOCK: Mutex<()> = Mutex::new(());

struct Browser {
    hash: String,
    /// Seconds since 1970.
    used: u64,
}

pub fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

fn hash(secret: &str) -> String {
    hex(Sha256::new().chain_update(secret))
}

/// The secret in a `Cookie` header, if it can be one of ours.
pub fn secret_in(header: &str) -> Option<&str> {
    let mut all = header
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='));
    let (_, secret) = all.find(|(name, _)| *name == COOKIE)?;
    let good = secret.len() == 64 && secret.bytes().all(|b| b.is_ascii_hexdigit());
    good.then_some(secret)
}

/// For `Set-Cookie`. No "Secure": Push Manager has no https.
pub fn cookie(secret: &str) -> String {
    let age = AGE.as_secs();
    format!("{COOKIE}={secret}; Max-Age={age}; Path=/api/plugins/window; HttpOnly; SameSite=Strict")
}

fn load(store: &Store, now: u64) -> Vec<Browser> {
    let data = top(&store.paths.dir).and_then(|dir| read(&dir, FILE.as_ref()));
    let all = data.ok().and_then(|data| parse(&data)).unwrap_or_default();
    let young = |b: &Browser| now.saturating_sub(b.used) < AGE.as_secs();
    all.into_iter().filter(young).collect()
}

fn parse(data: &[u8]) -> Option<Vec<Browser>> {
    let all: Value = serde_json::from_slice(data).ok()?;
    let one = |b: &Value| {
        let hash = b["sha256"].as_str().filter(|h| h.len() == 64)?.to_owned();
        let used = b["used"].as_u64()?;
        Some(Browser { hash, used })
    };
    all["browsers"].as_array()?.iter().map(one).collect()
}

fn save(store: &Store, all: &[Browser]) -> Result<(), String> {
    let one = |b: &Browser| json!({ "sha256": b.hash, "used": b.used });
    let all: Vec<_> = all.iter().map(one).collect();
    let text = json!({ "browsers": all }).to_string();
    let dir = top(&store.paths.dir)?;
    Ok(store.disk.write_as(&dir, FILE, text.as_bytes(), 0o600)?)
}

pub fn is_known(store: &Store, secret: Option<&str>, now: u64) -> bool {
    secret.is_some_and(|secret| {
        let hash = hash(secret);
        load(store, now).iter().any(|b| same(&b.hash, &hash))
    })
}

/// It is used now: 90 days from here. false: it is not known.
pub fn renew(store: &Store, secret: Option<&str>, now: u64) -> bool {
    let _one = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(hash) = secret.map(hash) else {
        return false;
    };
    let mut all = load(store, now);
    let Some(browser) = all.iter_mut().find(|b| same(&b.hash, &hash)) else {
        return false;
    };
    browser.used = now;
    if let Err(e) = save(store, &all) {
        log::line(&format!("window: {FILE}: {e}")); // it is known all the same
    }
    true
}

/// After a right PIN. Gives its new secret.
pub fn add(store: &Store, now: u64) -> Result<String, String> {
    let _one = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let secret: String = random::<32>().iter().map(|b| format!("{b:02x}")).collect();
    let mut all = load(store, now);
    all.sort_by_key(|b| std::cmp::Reverse(b.used));
    all.truncate(MOST - 1);
    all.push(Browser {
        hash: hash(&secret),
        used: now,
    });
    save(store, &all)?;
    Ok(secret)
}

pub fn forget_all(store: &Store) -> Result<(), String> {
    let _one = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    save(store, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::part::Part;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn who_is_known() {
        let part = Part::new();
        let store = super::super::tests::store(&part);
        let file = store.paths.dir.join(FILE);
        assert!(!is_known(&store, None, 5));
        let one = add(&store, 1000).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains(&one));
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(is_known(&store, Some(&one), 1001));
        assert!(!is_known(&store, Some(&"0".repeat(64)), 1001));
        // each use gives it 90 days more
        let late = 1000 + AGE.as_secs();
        assert!(renew(&store, Some(&one), late - 1));
        assert!(is_known(&store, Some(&one), late + 5));
        assert!(!is_known(&store, Some(&one), late + AGE.as_secs()));
        // the 21st takes the place of the one that was unused for longest
        for n in 1..=20 {
            add(&store, late + n).unwrap();
        }
        assert!(!is_known(&store, Some(&one), late + 30));
        let last = add(&store, late + 40).unwrap();
        assert!(is_known(&store, Some(&last), late + 41));
        for bad in ["", "{", "[]", r#"{"browsers":[{"sha256":5}]}"#] {
            fs::write(&file, bad).unwrap();
            assert!(!is_known(&store, Some(&last), late + 41), "{bad}");
        }
        let last = add(&store, late + 42).unwrap(); // a new file
        forget_all(&store).unwrap();
        assert!(!renew(&store, Some(&last), late + 43));
    }

    #[test]
    fn reads_the_cookie() {
        let secret = "ab".repeat(32);
        let set = cookie(&secret);
        let sent = format!("a=b; {}; c", set.split(';').next().unwrap());
        assert_eq!(secret_in(&sent), Some(&*secret));
        for bad in ["", "window_browser=", "window_browser=zz", "x=1"] {
            assert_eq!(secret_in(bad), None);
        }
        assert!(set.contains("; HttpOnly; SameSite=Strict") && set.contains("Max-Age=7776000;"));
    }
}
