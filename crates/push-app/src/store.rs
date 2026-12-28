//! What an add-on keeps: one JSON value in `data/<id>/settings.json`. Whole after a power cut, the old one or the new.

use serde_json::Value;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::Duration;

const FILE: &str = "settings.json";
const MOST: u64 = 1 << 20;

/// Null: nothing there yet, or it cannot be read. A damaged file is kept as `settings.json.bad`.
pub fn load(folder: &Path) -> Value {
    let path = folder.join(FILE);
    let mut text = vec![];
    match File::open(&path).and_then(|f| f.take(MOST).read_to_end(&mut text)) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Value::Null,
        Err(e) => {
            eprintln!("settings: {e}");
            return Value::Null;
        }
    }
    serde_json::from_slice(&text).unwrap_or_else(|e| {
        eprintln!("settings: {e}");
        let _ = fs::rename(&path, folder.join("settings.json.bad"));
        Value::Null
    })
}

pub fn save(folder: &Path, v: &Value) -> io::Result<()> {
    let text = v.to_string();
    if text.len() as u64 > MOST {
        let why = format!("{} bytes are too much, {MOST} at most", text.len());
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    fs::create_dir_all(folder)?;
    let new = folder.join("settings.json.new");
    let mut f = File::create(&new)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    fs::rename(new, folder.join(FILE))?;
    File::open(folder)?.sync_all()
}

/// Writes what comes: the first at once, then the newest after each `pause`, for a knob that is turned. Ends with the
/// other side.
pub(crate) fn run(folder: &Path, values: &Receiver<Value>, pause: Duration) {
    while let Ok(mut v) = values.recv() {
        while let Ok(newer) = values.try_recv() {
            v = newer;
        }
        if let Err(e) = save(folder, &v) {
            eprintln!("settings: {}: {e}", folder.display());
        }
        thread::sleep(pause);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::mpsc::channel;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let f = std::env::temp_dir().join(format!("push-app-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&f);
            Self(f)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn what_was_saved_is_there_again() {
        let t = Folder::new("again");
        let f = t.0.join("data/braids");
        assert_eq!(load(&f), Value::Null);
        for v in [json!({"grid": 2}), json!([1, "\u{e4}"])] {
            save(&f, &v).unwrap();
            assert_eq!(load(&f), v);
        }
        let names: Vec<_> = fs::read_dir(&f)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, [FILE]);
    }

    #[test]
    fn a_damaged_file_is_kept_and_does_not_stop_us() {
        let t = Folder::new("damaged");
        fs::create_dir_all(&t.0).unwrap();
        fs::write(t.0.join(FILE), "{\"grid\": 2").unwrap();
        assert_eq!(load(&t.0), Value::Null);
        let kept = fs::read_to_string(t.0.join("settings.json.bad")).unwrap();
        assert_eq!(kept, "{\"grid\": 2");
        save(&t.0, &json!(3)).unwrap();
        assert_eq!(load(&t.0), json!(3));
    }

    /// Else it is gone at the next start.
    #[test]
    fn what_cannot_be_read_again_is_not_written() {
        let t = Folder::new("big");
        save(&t.0, &json!("good")).unwrap();
        assert!(save(&t.0, &json!("x".repeat(MOST as usize))).is_err());
        assert_eq!(load(&t.0), json!("good"));
        let most = json!("x".repeat(MOST as usize - 2)); // and its two quotes
        save(&t.0, &most).unwrap();
        assert_eq!(load(&t.0), most);
    }

    #[test]
    fn many_changes_are_few_writes_and_the_last_one_counts() {
        let t = Folder::new("many");
        let (tx, rx) = channel();
        for i in 0..1000 {
            tx.send(json!(i)).unwrap();
        }
        drop(tx);
        let start = std::time::Instant::now();
        run(&t.0, &rx, Duration::from_millis(20));
        assert_eq!(load(&t.0), json!(999));
        assert!(start.elapsed() < Duration::from_millis(500));
    }
}
