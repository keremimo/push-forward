//! Looks at the screen and the button filter of a running Push, over SSH. Writes only to files in a
//! temporary folder of its own: the screen and the buttons of the Push stay as they are.
//!
//!   screencheck [SECONDS] [FOLDER OF PUSH DISPLAY]      10, /data/push-hack/hacks/push-display
#![forbid(unsafe_code)]

use push_draw::widgets::{ListRow, ListView, Theme, render_list};
use push_draw::{Canvas, FRAME_H, FRAME_W, Frame, encode, new_frame};
use push_screen::{DIR, Filter, Mirror, Pass, Screen};
use push_shm::{FRAME_BYTES, SHM_MAGIC, SHM_VERSION, TOTAL_BYTES};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Time of one kind of work: how often, all, longest.
#[derive(Default)]
struct Times(u32, Duration, Duration);

impl Times {
    fn of<T>(&mut self, work: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let r = work();
        let took = start.elapsed();
        *self = Times(self.0 + 1, self.1 + took, self.2.max(took));
        r
    }
    fn say(&self, what: &str) {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let each = ms(self.1) / f64::from(self.0.max(1));
        println!(
            "{what}: {} times, {each:.3} ms each, longest {:.3} ms",
            self.0,
            ms(self.2)
        );
    }
}

fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let secs: u64 = args.first().map_or(Ok(10), |s| s.parse())?;
    let dir = Path::new(args.get(1).map_or(DIR, |s| s));
    let temp = Temp(std::env::temp_dir().join(format!("screencheck-{}", std::process::id())));
    std::fs::create_dir(&temp.0)?;
    let mut frame = new_frame();
    look_at_mirror(dir, secs, &mut frame);
    look_at_filter(dir, &temp.0)?;
    own_files(&temp.0, &mut frame)
}

fn look_at_mirror(dir: &Path, secs: u64, frame: &mut Frame) {
    let m = Mirror::at(&dir.join("mirror"));
    m.ensure();
    if !m.connected() {
        return println!("mirror: not there, or not ready");
    }
    let (mut reads, mut last, start) = (Times::default(), None, Instant::now());
    let (mut new, mut left_out, mut half) = (0u32, 0u32, 0u32);
    while start.elapsed() < Duration::from_secs(secs) {
        match reads.of(|| m.read(frame)) {
            None => half += 1,
            Some(seq) => {
                if let Some(last) = last.filter(|l| *l != seq) {
                    new += 1;
                    left_out += (seq.wrapping_sub(last) / 2).saturating_sub(1);
                }
                last = Some(seq);
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    reads.say("mirror, read");
    println!("mirror: {new} new frames, {left_out} not seen, {half} times no whole frame (want 0)");
    println!("mirror: new file since the start: {}", m.recheck());
}

/// On copies: Filter itself makes and changes files.
fn look_at_filter(dir: &Path, temp: &Path) -> Res<()> {
    for name in ["midiflt", "midipass"] {
        match std::fs::read(dir.join(name)) {
            Ok(b) => std::fs::write(temp.join(name), &b[..b.len().min(64)])?,
            Err(e) => println!("{name}: {e}"),
        }
    }
    let f = Filter::at(temp);
    if !f.ensure() {
        return Err("no filter in the temporary folder".into());
    }
    let Pass { ccs, pads, .. } = f.pass();
    let ccs: Vec<u32> = (0..128).filter(|n| ccs >> n & 1 == 1).collect();
    println!("filter: on {}, Live gets CCs {ccs:?}, pads {pads}", f.on());

    let mut times = Times::default();
    for i in 0..10_000u32 {
        times.of(|| {
            let ccs = i.into();
            f.set(
                i % 2 == 0,
                Pass {
                    ccs,
                    pads: true,
                    region: None,
                },
            );
            f.on()
        });
    }
    times.say("filter, own file, pass lists and on");
    Ok(())
}

/// A list screen, as push-manager draws it, into a framebuf of our own.
fn own_files(temp: &Path, frame: &mut Frame) -> Res<()> {
    let path = temp.join("framebuf");
    let mut file = [SHM_MAGIC, SHM_VERSION, 0, 0]
        .map(u32::to_le_bytes)
        .concat();
    file.resize(16 + TOTAL_BYTES, 0);
    std::fs::write(&path, &file)?;
    drop(file);
    let s = Screen::at(&path);
    if s.ensure() != Some(0) {
        return Err("own framebuf does not connect".into());
    }
    let mut c = Canvas::new(FRAME_W, FRAME_H);
    let t = &Theme::DEFAULT;
    let row = ListRow {
        text: "A folder with a name",
        bg: t.black,
        text_col: t.dir_color,
        ..ListRow::default()
    };
    let (mut all, mut write) = (Times::default(), Times::default());
    for i in 0..1000 {
        all.of(|| {
            c.fill(0, 0, 960, 160, t.black);
            let list = ListView {
                rows: &[row; 20],
                cursor: i % 7,
                breadcrumb: "/data/Music",
                ..ListView::default()
            };
            render_list(&mut c, t, &list, 18, 960, 16, 142);
            encode(&c, frame);
            write.of(|| s.write(frame))
        })?;
    }
    all.say("own file, draw and write a list");
    write.say("own file, of it write");
    let bytes = std::fs::read(&path)?;
    let (a, b) = bytes[16..].split_at(FRAME_BYTES);
    let same = s.frame_seq() == 1000 && a == &frame[..] && a == b;
    println!("own file: last frame is in it: {same}");
    drop(bytes);
    for l in std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
    {
        if ["VmRSS", "RssAnon", "RssFile", "RssShmem"]
            .iter()
            .any(|n| l.starts_with(n))
        {
            println!("{}", l.split_whitespace().collect::<Vec<_>>().join(" "));
        }
    }
    if same {
        Ok(())
    } else {
        Err("wrong bytes".into())
    }
}
