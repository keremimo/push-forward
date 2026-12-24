//! picture of the screen. mirror: what the panel really shows, live in a browser. screenshot: what
//! we drew last. Only reads the files of the hook.
//!
//! Nothing runs without a viewer. The hook sends the same picture many times a second: a look at its
//! number costs nothing, new pixels are encoded once, whoever asks.

use crate::web::{App, Refused, work};
use axum::Router;
use axum::body::Bytes;
use axum::extract::RawQuery;
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use percent_encoding::percent_decode_str;
use png::{ColorType, DeflateCompression, EncodingError, Filter};
use push_draw::{FRAME_H, FRAME_W, Frame, new_frame};
use push_screen::{Mirror, Screen, Watch};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, MutexGuard};
use tokio::time::timeout;

/// All routes are here. false: Go answers them.
pub const READY: bool = true;

/// Between two reads of the hook's picture: at most 15 a second.
const GAP: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 66 });
/// "Nothing new" is said after this time at the latest. Each request costs far more than a look.
const HOLD: Duration = Duration::from_secs(1);
/// Between two looks for new files, after an install of Push Display.
const LOOK: Duration = Duration::from_secs(5);
/// Buffers stay so long after the last request.
const KEEP: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });
/// Mirror: each pixel is 2x2.
const TWICE: usize = 2;

const QUIET: &str = "Push Hack's screen is off for a system update.";
const NO_MIRROR: &str =
    "display mirror not available (needs the newer push_hook.so, loaded by a Push3 restart)";
const NO_HOOK: &str = "display hook not connected (is push-display deployed and Push3 running?)";

pub fn routes(app: Arc<App>) -> Router {
    routes_at(app, Path::new(push_screen::DIR))
}

fn routes_at(app: Arc<App>, dir: &Path) -> Router {
    let desk = Arc::new(Mutex::new(Desk {
        app,
        mirror: Mirror::at(&dir.join("mirror")),
        watch: Screen::watch(&dir.join("framebuf")),
        looked: None,
        frame: None,
        last: None,
        sum: None,
        until: Instant::now(),
        timer: false,
    }));
    let (page, frame, shot) = (desk.clone(), desk.clone(), desk);
    let turns = Arc::default();
    Router::new()
        .route(
            "/api/display/mirror",
            any(async move |method| mirror_page(method, page).await),
        )
        .route(
            "/api/display/mirror/frame",
            any(async move |method, RawQuery(query)| {
                mirror_frame(method, query, frame, turns).await
            }),
        )
        .route(
            "/api/display/screenshot",
            any(async move || screenshot(shot).await),
        )
}

async fn mirror_page(method: Method, desk: Arc<Mutex<Desk>>) -> Result<Response, Refused> {
    only_get(method)?;
    while !desk.lock().await.has_mirror()? {
        if at_desk(&desk, Desk::find_mirror).await?.is_some() {
            break;
        }
    }
    Ok(([(CONTENT_TYPE, "text/html; charset=utf-8")], PAGE).into_response())
}

/// The newest picture, its number in X-Mirror-Seq. `since` is this number: we go on looking, and only
/// after HOLD without a new one it is 204, nothing sent. The page asks again right after that.
async fn mirror_frame(
    method: Method,
    query: Option<String>,
    desk: Arc<Mutex<Desk>>,
    turns: Arc<Mutex<()>>,
) -> Result<Response, Refused> {
    only_get(method)?;
    let since = since(&query.unwrap_or_default());
    let end = Instant::now() + HOLD;
    let mut turn = None;
    // viewer gone: ends at the next await
    let (png, number) = loop {
        let mut open = open(&desk).await;
        let known = if open.has_mirror()? {
            open.known()
        } else {
            None
        };
        drop(open);
        if let Some((png, number, due)) = known {
            if since != Some(number) || due > end {
                break (png, number);
            }
            turn = None;
            // all viewers wait for the same moment. the first one looks, the others find it done
            tokio::time::sleep_until(due.into()).await;
        } else if turn.is_none() {
            // one goes for a thread, not each. it can wait long for one: then the others go too
            turn = Some(timeout(HOLD, turns.lock()).await.ok());
        } else if let Some((png, number)) = at_desk(&desk, Desk::newest).await?
            && (since != Some(number) || Instant::now() >= end)
        {
            break (png, number);
        }
    };
    let headers = [
        (CACHE_CONTROL.as_str(), "no-store".into()),
        ("x-mirror-seq", number.to_string()),
    ];
    if since == Some(number) {
        return Ok((StatusCode::NO_CONTENT, headers).into_response());
    }
    Ok((headers, [(CONTENT_TYPE, "image/png")], png).into_response())
}

/// What we drew last. The screen shows it only if the mode is not 0.
async fn screenshot(desk: Arc<Mutex<Desk>>) -> Result<Response, Refused> {
    let (png, mode) = loop {
        if let Some(shot) = at_desk(&desk, Desk::shot).await? {
            break shot;
        }
        drop(desk.lock().await); // our turn
    };
    let headers = [
        (CONTENT_TYPE.as_str(), "image/png".into()),
        (
            CONTENT_DISPOSITION.as_str(),
            r#"attachment; filename="push-screenshot.png""#.into(),
        ),
        ("x-display-mode", mode.to_string()),
    ];
    Ok((headers, png).into_response())
}

fn only_get(method: Method) -> Result<(), Refused> {
    if method == Method::GET {
        return Ok(());
    }
    Err(Refused::new(StatusCode::METHOD_NOT_ALLOWED, "GET only"))
}

fn missing(text: impl Into<String>) -> Refused {
    Refused::new(StatusCode::SERVICE_UNAVAILABLE, text)
}

/// The first `since`, as Go reads it: a pair that is badly escaped does not count.
fn since(query: &str) -> Option<u32> {
    let plain = |s: &str| {
        let mut parts = s.split('%');
        parts.next();
        let hex = |p: &str| p.len() > 1 && p.as_bytes()[..2].iter().all(u8::is_ascii_hexdigit);
        parts
            .all(hex)
            .then(|| percent_decode_str(s).collect::<Vec<u8>>())
    };
    let mut pairs = query
        .split('&')
        .filter(|p| !p.contains(';'))
        .filter_map(|p| {
            let (key, value) = p.split_once('=').unwrap_or((p, ""));
            Some((plain(key)?, plain(value)?))
        });
    let (_, value) = pairs.find(|(key, _)| key == b"since")?;
    // parse alone takes "+8"
    let digits = value.iter().all(u8::is_ascii_digit);
    String::from_utf8(value)
        .ok()
        .filter(|_| digits)?
        .parse()
        .ok()
}

/// One for all requests: one frame in memory, one encoding at a time.
struct Desk {
    app: Arc<App>,
    mirror: Mirror,
    watch: Watch,
    /// Last look for new files.
    looked: Option<Instant>,
    /// To read into.
    frame: Option<Box<Frame>>,
    last: Option<Last>,
    /// Of the pixels of the last picture, and its number. Stays when the buffers go.
    sum: Option<(u64, u32)>,
    /// Buffers go then, if the timer runs.
    until: Instant,
    timer: bool,
}

struct Last {
    png: Bytes,
    /// Of the hook, when we looked last. The number of the picture is in `sum`.
    hook: u32,
    at: Instant,
}

/// Runs `f` in a thread. None: another request was at the desk, wait for it and look again. So nothing
/// is locked while we wait for a thread, and no thread waits for the lock.
async fn at_desk<T: Send + 'static>(
    desk: &Arc<Mutex<Desk>>,
    f: fn(&mut Desk) -> Result<T, Refused>,
) -> Result<Option<T>, Refused> {
    let desk = desk.clone();
    // runs to its end, also when the viewer has gone
    let done = work(move || {
        let Ok(mut open) = desk.try_lock() else {
            return Ok(None);
        };
        keep(&desk, &mut open); // the timer can have run out meanwhile
        f(&mut open).map(Some)
    });
    done.await
}

/// Its turn, for a request that needs buffers.
async fn open(desk: &Arc<Mutex<Desk>>) -> MutexGuard<'_, Desk> {
    let mut open = desk.lock().await;
    keep(desk, &mut open);
    open
}

/// Buffers stay from now on for KEEP. Sets the timer that drops them.
fn keep(desk: &Arc<Mutex<Desk>>, open: &mut Desk) {
    open.until = Instant::now() + KEEP;
    if !open.timer {
        open.timer = true;
        let desk = desk.clone();
        tokio::spawn(async move {
            loop {
                let until = {
                    let mut desk = desk.lock().await;
                    if desk.until <= Instant::now() {
                        (desk.frame, desk.last, desk.timer) = (None, None, false);
                        return;
                    }
                    desk.until
                };
                tokio::time::sleep_until(until.into()).await;
            }
        });
    }
}

impl Desk {
    /// true: the mirror is there, no need to look at any path.
    fn has_mirror(&self) -> Result<bool, Refused> {
        if self.app.quiet() {
            return Err(missing(QUIET));
        }
        Ok(self.mirror.connected() && !self.must_look())
    }

    fn must_look(&self) -> bool {
        self.looked.is_none_or(|at| at.elapsed() >= LOOK)
    }

    /// Can wait for the disk, as all below. Not in a quiet start.
    fn look(&mut self) {
        if !self.must_look() {
            return;
        }
        self.looked = Some(Instant::now());
        self.watch.recheck();
        if self.mirror.recheck()
            && let Some(last) = &mut self.last
        {
            last.hook = 0; // a new file can have the same number
        }
    }

    fn find_mirror(&mut self) -> Result<(), Refused> {
        self.mirror.ensure();
        self.look();
        if self.mirror.connected() {
            return Ok(());
        }
        Err(missing(NO_MIRROR))
    }

    /// The last picture and when to look again, if the hook has sent nothing since, or it is too early.
    fn known(&mut self) -> Option<(Bytes, u32, Instant)> {
        let (last, (_, number)) = (self.last.as_mut()?, self.sum?);
        if last.at.elapsed() >= GAP {
            let hook = self.mirror.seq();
            if hook == 0 || hook != last.hook {
                return None;
            }
            last.at = Instant::now(); // a look too: Push3 can hang, or be stopped
        }
        Some((last.png.clone(), number, last.at + GAP))
    }

    fn newest(&mut self) -> Result<(Bytes, u32), Refused> {
        self.find_mirror()?;
        if let Some((png, number, _)) = self.known() {
            return Ok((png, number));
        }
        let frame = self.frame.get_or_insert_with(new_frame);
        let hook = self.mirror.read(frame);
        let hook = hook.ok_or_else(|| missing("no mirror frame yet"))?;
        let at = Instant::now();
        let sum = sum_of(&frame[..]);
        let again = self.sum.filter(|(was, _)| *was == sum); // same picture sent again
        let number = match (again, self.sum) {
            (Some((_, number)), _) => number,
            // a new file can have the number that viewers know. the hook's own are even
            (_, Some((_, number))) if number == hook => hook | 1,
            _ => hook,
        };
        let png = match self.last.take() {
            Some(last) if again.is_some() => last.png,
            _ => encode(frame, TWICE)?,
        };
        self.sum = Some((sum, number));
        self.last = Some(Last {
            png: png.clone(),
            hook,
            at,
        });
        Ok((png, number))
    }

    fn shot(&mut self) -> Result<(Bytes, u32), Refused> {
        if !self.app.quiet() {
            self.watch.ensure();
            self.look();
        }
        let frame = self.frame.get_or_insert_with(new_frame);
        let mode = self.watch.read_whole(frame);
        let mode = mode.ok_or_else(|| missing(NO_HOOK))?;
        Ok((encode(frame, 1)?, mode))
    }
}

/// To know a picture again without a second frame. Much faster than DefaultHasher alone, and this runs
/// 15 times a second for one viewer. Both halves of the product count: with the low one alone, a
/// changed top bit moves to one known place, and the next word can take it back.
fn sum_of(frame: &[u8]) -> u64 {
    let mut lanes = [1u64, 2, 3, 4];
    for words in frame.as_chunks::<32>().0 {
        for (lane, word) in lanes.iter_mut().zip(words.as_chunks().0) {
            let mixed = u128::from(*lane ^ u64::from_le_bytes(*word)) * 0x9e37_79b9_7f4a_7c15;
            *lane = mixed as u64 ^ (mixed >> 64) as u64;
        }
    }
    let mut sum = DefaultHasher::new();
    lanes.hash(&mut sum);
    sum.finish()
}

/// PNG of a frame, each pixel `scale` times. Row by row: the big picture is never in memory.
fn encode(frame: &Frame, scale: usize) -> Result<Bytes, Refused> {
    let png = write_png(frame, scale).map_err(|e| {
        Refused::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("encode png: {e}"),
        )
    })?;
    Ok(png.into())
}

fn write_png(frame: &Frame, scale: usize) -> Result<Vec<u8>, EncodingError> {
    let mut png = Vec::with_capacity(32 << 10);
    let (w, h) = (FRAME_W * scale, FRAME_H * scale);
    let mut encoder = png::Encoder::new(&mut png, w as u32, h as u32);
    encoder.set_color(ColorType::Rgb);
    // measured with pictures of Live. mirror: speed counts, 10 % to 14 % bigger than Go's. screenshot:
    // level 1 would be 40 % bigger. fdeflate is faster, but 60 %. None as filter: 150 % for a gradient
    encoder.set_deflate_compression(DeflateCompression::Level(if scale == 1 { 2 } else { 1 }));
    let mut writer = encoder.write_header()?;
    let mut rows = writer.stream_writer_with_size(16 << 10)?;
    let mut row = vec![0; w * 3];
    for line in frame.chunks_exact(frame.len() / FRAME_H) {
        for (to, pixel) in row.chunks_exact_mut(3 * scale).zip(line.as_chunks().0) {
            let v = u16::from_le_bytes(*pixel);
            let (r, g, b) = (v & 0x1f, v >> 5 & 0x3f, v >> 11);
            let rgb = [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2].map(|c| c as u8);
            to.as_chunks_mut().0.fill(rgb);
        }
        rows.set_filter(Filter::Paeth);
        rows.write_all(&row)?;
        rows.set_filter(Filter::Up); // same row again: only zeros
        for _ in 1..scale {
            rows.write_all(&row)?;
        }
    }
    rows.finish()?;
    writer.finish()?;
    Ok(png)
}

/// One picture after the other, not a stream: Chrome shows the newest one of a stream late.
const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>Push mirror</title>
<style>html,body{margin:0;background:#111;height:100%}canvas{width:960px;max-width:100%;image-rendering:auto;display:block}</style>
<canvas id=c width=1920 height=320></canvas>
<script>
const ctx=document.getElementById('c').getContext('2d');let since=0;
const wait=ms=>new Promise(r=>setTimeout(r,ms));
(async function loop(){for(;;){try{
 const r=await fetch('/api/display/mirror/frame?since='+since,{cache:'no-store'});
 if(r.status===200){since=r.headers.get('X-Mirror-Seq');ctx.drawImage(await createImageBitmap(await r.blob()),0,0);}
 else await wait(r.status===204?16:500);
}catch(e){await wait(500);}}})();
</script>"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::go::{Folder, Go, hello, until};
    use push_draw::to_wire;
    use std::collections::HashSet;
    use std::fs;
    use std::io::Read;
    use std::os::unix::fs::FileExt;
    use std::os::unix::net::UnixStream;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use std::thread::sleep;

    /// Not a test: the Rust part, with the files of the hook in config_dir.
    #[test]
    #[ignore = "the others start it"]
    fn started_part() {
        let e = crate::web::run(&["picture"], |app| {
            let dir = app.hello.config_dir.clone();
            routes_at(app, &dir).route("/api/display/busy", any(all_threads_busy))
        });
        crate::log::line(&format!("ends: {e}"));
        std::process::exit(1);
    }

    const BUSY: Duration = Duration::from_secs(3);

    /// Answers at once. Then no `work` finds a thread for so long.
    async fn all_threads_busy() {
        for _ in 0..24 {
            tokio::spawn(work(|| {
                sleep(BUSY);
                Ok(())
            }));
        }
        tokio::task::yield_now().await;
    }

    /// Again, if the machine was too busy: false says nothing about us.
    fn in_time(f: impl FnMut(u32) -> bool) {
        assert!((1..=20).any(f), "never in time");
    }

    fn start(t: &Folder, quiet: bool) -> Go {
        let mut command = Command::new(std::env::current_exe().unwrap());
        let me = "picture::tests::started_part";
        command.args(["--exact", me, "--ignored", "--nocapture"]);
        let go = Go::new(command, &t.0);
        go.send(&hello(&t.0, quiet), &[]);
        go.want_ready(r#"{"ready":["picture"]}"#);
        go
    }

    #[derive(Debug, PartialEq)]
    struct Answer {
        status: u16,
        head: String,
        body: Vec<u8>,
    }

    impl Answer {
        fn number(&self) -> u32 {
            let line = self
                .head
                .lines()
                .find_map(|l| l.strip_prefix("x-mirror-seq: "));
            line.expect("no number").parse().unwrap()
        }
        #[track_caller]
        fn refused(&self, status: u16, text: &str) {
            let body = String::from_utf8_lossy(&self.body);
            assert_eq!((self.status, &*body), (status, &*format!("{text}\n")));
            assert!(
                self.head
                    .contains("content-type: text/plain; charset=utf-8")
            );
        }
    }

    fn ask_on(stream: &mut UnixStream, method: &str, path: &str) -> Answer {
        write!(
            stream,
            "{method} /api/display/{path} HTTP/1.1\r\nHost: push\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        read_answer(stream)
    }

    fn read_answer(stream: &mut UnixStream) -> Answer {
        let mut all = Vec::new();
        stream.read_to_end(&mut all).unwrap();
        let end = all
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("no answer")
            + 4;
        let body = all.split_off(end);
        let head = String::from_utf8(all).unwrap().to_lowercase();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        Answer { status, head, body }
    }

    fn get(go: &Go, path: &str) -> Answer {
        ask_on(&mut go.connect(), "GET", path)
    }

    /// The mirror, after the pause between two pictures.
    fn frame(go: &Go, query: &str) -> Answer {
        sleep(GAP + Duration::from_millis(10));
        get(go, &format!("mirror/frame{query}"))
    }

    /// All colours, and noise in the edge that nobody sees.
    fn picture(n: usize) -> Box<Frame> {
        let mut f = new_frame();
        for (i, p) in f.as_chunks_mut().0.iter_mut().enumerate() {
            *p = ((i * 67 + i / 1024 * n * 977) as u16).to_le_bytes();
        }
        f
    }

    fn put(t: &Folder, name: &str, head: [u32; 4], pixels: &[&Frame]) {
        let mut bytes = head.map(u32::to_le_bytes).concat();
        pixels.iter().for_each(|f| bytes.extend(&f[..]));
        fs::write(t.0.join("new"), bytes).unwrap();
        fs::rename(t.0.join("new"), t.0.join(name)).unwrap();
    }
    fn wire(f: &Frame) -> Box<Frame> {
        let mut out = new_frame();
        to_wire(f, &mut out);
        out
    }
    fn put_mirror(t: &Folder, seq: u32, f: &Frame) {
        put(t, "mirror", [0x4d49_5252, 1, seq, 0], &[&wire(f)]);
    }
    fn put_framebuf(t: &Folder, mode: u32, f: &Frame) {
        put(t, "framebuf", [0x5055_5348, 1, mode, 1], &[f, f]);
    }
    /// The hook: the next picture, into the file that is there.
    fn send(t: &Folder, seq: u32, f: Option<&Frame>) {
        let file = fs::File::options()
            .write(true)
            .open(t.0.join("mirror"))
            .unwrap();
        if let Some(f) = f {
            file.write_all_at(&wire(f)[..], 16).unwrap();
        }
        file.write_all_at(&seq.to_le_bytes(), 8).unwrap();
    }

    /// The PNG shows this frame, each pixel `scale` times.
    #[track_caller]
    fn shows(png: &[u8], f: &Frame, scale: usize) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut got = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut got).unwrap();
        let size = (FRAME_W * scale, FRAME_H * scale);
        assert_eq!((info.width as usize, info.height as usize), size);
        assert_eq!(info.color_type, ColorType::Rgb);
        let mut want = push_draw::Canvas::new(FRAME_W, FRAME_H);
        push_draw::decode(f, &mut want);
        for (i, p) in got.as_chunks::<3>().0.iter().enumerate() {
            let (x, y) = (i % size.0 / scale, i / size.0 / scale);
            let c = want.pixels()[y * FRAME_W + x];
            assert_eq!(*p, [c.r, c.g, c.b], "{x} {y}");
        }
    }

    #[test]
    fn png_has_the_pixels() {
        let mut gray = new_frame();
        gray.fill(0x55);
        for f in [new_frame(), gray, picture(0), picture(3)] {
            for scale in [1, 2, 3] {
                shows(&write_png(&f, scale).unwrap(), &f, scale);
            }
        }
    }

    #[test]
    fn each_pixel_counts_in_the_sum() {
        let mut f = picture(1);
        let mut seen = HashSet::from([sum_of(&f[..])]);
        for i in (0..f.len()).step_by(999) {
            f[i] ^= 1;
            assert!(seen.insert(sum_of(&f[..])), "{i}");
        }
        f.rotate_left(32); // same words, other places
        assert!(seen.insert(sum_of(&f[..])));
    }

    // The next word of the same lane must not take a change back.
    #[test]
    fn two_changes_do_not_cancel_out() {
        let sum = |bits: &[usize]| {
            let mut f = [0x35; 256];
            bits.iter().for_each(|b| f[b / 8] ^= 1 << (b % 8));
            sum_of(&f[..])
        };
        let next = 32 * 8;
        for bit in 0..64 {
            let mut seen = HashSet::from([sum(&[]), sum(&[bit])]);
            for a in 0..64 {
                assert!(seen.insert(sum(&[bit, next + a])), "{bit} {a}");
                for b in a + 1..64 {
                    let new = seen.insert(sum(&[bit, next + a, next + b]));
                    assert!(new, "{bit} {a} {b}");
                }
            }
        }
        // one pixel, and the one 14 to its right: blue a little different
        let was = picture(1);
        for at in (0..was.len() - 64).step_by(2 * 1001) {
            let mut f = was.clone();
            f[at / 8 * 8 + 7] ^= 0x80;
            f[at / 8 * 8 + 32 + 3] ^= 0x10;
            assert_ne!(sum_of(&f[..]), sum_of(&was[..]), "{at}");
        }
    }

    #[test]
    fn since_as_go_reads_it() {
        for (query, want) in [
            ("since=8", Some(8)),
            ("a=1&since=08", Some(8)),
            ("since=8&since=9", Some(8)),
            ("since=%zz&since=9", Some(9)), // badly escaped: Go drops the pair
            ("since=8;&since=9", Some(9)),
            ("%73ince=%38", Some(8)),
            ("since=4294967295", Some(u32::MAX)),
            ("since=4294967304", None),
            ("since=x&since=9", None),
            ("since=+8", None),
            ("since=%2B8", None),
            ("since=-8", None),
            ("since=8%", None),
            ("since=", None),
            ("since", None),
            ("", None),
        ] {
            assert_eq!(since(query), want, "{query}");
        }
    }

    #[test]
    fn mirror_counts_pictures() {
        let t = Folder::new();
        put_mirror(&t, 8, &picture(1));
        let go = start(&t, false);
        let first = frame(&go, "");
        assert_eq!((first.status, first.number()), (200, 8));
        assert!(first.head.contains("content-type: image/png\r\n"));
        assert!(first.head.contains("cache-control: no-store\r\n"));
        shows(&first.body, &picture(1), 2);

        let none = frame(&go, "?since=8");
        assert_eq!((none.status, none.number(), none.body.len()), (204, 8, 0));
        assert!(!none.head.contains("content-type"));
        send(&t, 10, None);
        let same = frame(&go, "?since=8");
        assert_eq!(
            (same.status, same.number()),
            (204, 8),
            "same picture sent again"
        );
        send(&t, 12, Some(&picture(2)));
        let new = frame(&go, "?since=8");
        assert_eq!((new.status, new.number()), (200, 12));
        shows(&new.body, &picture(2), 2);

        send(&t, 15, Some(&picture(3))); // half a frame, for ever. 13 is still "12"
        frame(&go, "").refused(503, "no mirror frame yet");
        send(&t, 16, Some(&picture(2)));
        assert_eq!(frame(&go, "?since=12").status, 204, "it had not changed");
        // a screenshot takes the same buffer
        put_framebuf(&t, 0, &picture(5));
        assert_eq!(get(&go, "screenshot").status, 200);
        send(&t, 18, None);
        assert_eq!(frame(&go, "?since=12").status, 204);
    }

    #[test]
    fn at_most_15_a_second() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(0));
        let go = start(&t, false);
        let mut f = picture(1);
        let (start, mut n, mut seen) = (Instant::now(), 2u32, HashSet::new());
        while seen.len() < 7 {
            n += 2;
            f[..4].copy_from_slice(&n.to_le_bytes());
            send(&t, n, Some(&f));
            seen.insert(get(&go, "mirror/frame").number());
            assert!(start.elapsed() < Duration::from_secs(30), "{}", seen.len());
        }
        // one less: the first and the last answer can take different times
        assert!(start.elapsed() > GAP * 5, "{:?}", start.elapsed());
    }

    // the test above can be slow for another reason: encoding
    #[test]
    fn no_look_before_its_time() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let go = start(&t, false);
        in_time(|n| {
            let seq = n * 10;
            let new = picture(seq as usize + 4); // slow here
            look_now(&t, &go, seq);
            sleep(GAP);
            let looked = Instant::now(); // the number stands still: this look takes no time
            assert_eq!(get(&go, "mirror/frame").number(), seq);
            send(&t, seq + 4, Some(&new));
            let number = get(&go, "mirror/frame").number();
            let late = looked.elapsed() >= GAP;
            assert!(late || number == seq, "{number}");
            !late
        });
    }

    /// Shows picture `seq` with this number, then looks once more: the next look is due after GAP. The
    /// first look is no good for that, encoding takes long in a test build. Gives a time before it.
    fn look_now(t: &Folder, go: &Go, seq: u32) -> Instant {
        sleep(GAP);
        send(t, seq, Some(&picture(seq as usize)));
        assert_eq!(get(go, "mirror/frame").number(), seq);
        sleep(GAP);
        send(t, seq + 2, None);
        let before = Instant::now();
        assert_eq!(get(go, "mirror/frame").number(), seq);
        before
    }

    fn ask_later(go: &Go, query: &str) -> UnixStream {
        let mut line = go.connect();
        write!(line, "GET /api/display/mirror/frame{query} HTTP/1.1\r\nHost: push\r\nConnection: close\r\n\r\n").unwrap();
        line
    }

    #[test]
    fn nothing_new_is_said_after_a_second() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let go = start(&t, false);
        in_time(|n| {
            let seq = n * 10;
            look_now(&t, &go, seq);
            let asked = Instant::now();
            let same = get(&go, &format!("mirror/frame?since={seq}"));
            let took = asked.elapsed();
            assert_eq!((same.status, same.number()), (204, seq));
            assert!(took >= HOLD - GAP, "{took:?}");
            took < HOLD + GAP / 4
        });
    }

    #[test]
    fn a_new_picture_goes_out_with_the_next_look() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let go = start(&t, false);
        // before the first look, and between two later ones
        for wait in [GAP / 4, GAP * 3 / 2] {
            in_time(|n| {
                let seq = n * 10 + wait.as_millis() as u32 * 100;
                let looked = look_now(&t, &go, seq);
                let mut line = ask_later(&go, &format!("?since={seq}"));
                sleep(wait);
                send(&t, seq + 4, Some(&picture(seq as usize + 4)));
                let late = looked.elapsed() >= HOLD - GAP;
                // the number says when it was seen first. time says nothing: encoding is slow here
                sleep(GAP * 5 / 4);
                send(&t, seq + 6, None);
                let new = read_answer(&mut line);
                if late || new.number() != seq + 4 {
                    return false;
                }
                assert_eq!(new.status, 200);
                assert!(looked.elapsed() >= GAP);
                shows(&new.body, &picture(seq as usize + 4), 2);
                true
            });
        }
    }

    // No Push app, or it hangs: the number stands, and nobody reads the pixels. That would also happen
    // if the buffers went while somebody waits.
    #[test]
    fn a_number_that_stands_still_is_waited_for_too() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let go = start(&t, false);
        in_time(|n| {
            let seq = n * 10;
            sleep(GAP);
            send(&t, seq, Some(&picture(seq as usize)));
            let begin = Instant::now();
            assert_eq!(get(&go, "mirror/frame").number(), seq);
            send(&t, seq, Some(&picture(1)));
            let late = begin.elapsed() >= KEEP / 2;
            let start = Instant::now();
            let path = format!("mirror/frame?since={seq}");
            let all = [(); 5].map(|_| get(&go, &path).status); // longer than KEEP
            assert!(late || all == [204; 5], "{all:?}");
            assert!(late || start.elapsed() >= (HOLD - GAP) * 5);
            send(&t, seq + 2, None);
            // the last look can have been just before
            let new = [(); 2].map(|_| get(&go, &path));
            assert!(late || new.iter().any(|a| (a.status, a.number()) == (200, seq + 2)));
            !late
        });
    }

    // They come one after the other, and the hook sends the same picture again.
    #[test]
    fn each_viewer_waits_a_second_of_his_own() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let go = start(&t, false);
        in_time(|n| {
            let seq = n * 1000;
            look_now(&t, &go, seq);
            let done = AtomicBool::new(false);
            let ask = || {
                let asked = Instant::now();
                let same = get(&go, &format!("mirror/frame?since={seq}"));
                assert_eq!(same.status, 204);
                asked.elapsed()
            };
            let longest = std::thread::scope(|s| {
                s.spawn(|| {
                    for more in (2..900).step_by(2) {
                        if done.load(SeqCst) {
                            break;
                        }
                        send(&t, seq + more, None);
                        sleep(GAP / 10);
                    }
                });
                let mut viewers = Vec::new();
                for _ in 0..8 {
                    viewers.push(s.spawn(ask));
                    sleep(HOLD / 5);
                }
                let all = viewers.into_iter().map(|v| v.join().unwrap());
                let longest = all.max();
                done.store(true, SeqCst);
                longest
            });
            longest.unwrap() < HOLD + GAP / 2
        });
    }

    /// How often a thread of the part went to sleep, all together. Fewer than before: one has ended.
    fn sleeps(go: &Go) -> i64 {
        let all = fs::read_dir(format!("/proc/{}/task", go.child.id())).unwrap();
        let texts = all.filter_map(|t| fs::read_to_string(t.ok()?.path().join("status")).ok());
        let count = |text: String| {
            let mut lines = text.lines();
            let n = lines.find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"));
            n.unwrap().trim().parse::<i64>().unwrap()
        };
        texts.map(count).sum()
    }

    // The hook sends the same picture again: each look copies it.
    #[test]
    fn all_viewers_share_one_look() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let mut in_a_row = 0; // once can be luck
        in_time(|n| {
            let go = start(&t, false); // a new one: no threads from the last try
            let (mut took, mut more_threads) = ([0i64; 2], false);
            for (took, viewers) in took.iter_mut().zip([1, 30]) {
                let seq = n * 100 + viewers * 2;
                look_now(&t, &go, seq);
                let since = format!("?since={seq}");
                let mut held: Vec<_> = (0..viewers).map(|_| ask_later(&go, &since)).collect();
                sleep(GAP / 4);
                let threads = of_process(&go, "status", "Threads:");
                let before = sleeps(&go);
                for more in 1..=2 {
                    send(&t, seq + 2 + more * 2, None);
                    sleep(GAP);
                }
                *took = sleeps(&go) - before;
                more_threads |= of_process(&go, "status", "Threads:") > threads;
                held.iter_mut()
                    .for_each(|h| assert_eq!(read_answer(h).status, 204));
            }
            let shared = !more_threads && took[1] <= took[0] + 10;
            in_a_row = if shared { in_a_row + 1 } else { 0 };
            in_a_row == 3
        });
    }

    #[test]
    fn no_look_after_the_viewer_has_gone() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let go = start(&t, false);
        in_time(|_| {
            frame(&go, "");
            let line = ask_later(&go, "?since=2");
            sleep(GAP / 2);
            drop(line);
            sleep(GAP);
            let before = sleeps(&go);
            sleep(GAP * 7 / 2);
            sleeps(&go) <= before + 1 // the timer of the buffers. looks would be three
        });
    }

    #[test]
    fn who_lacks_the_picture_never_waits() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        put_framebuf(&t, 0, &picture(1));
        let go = start(&t, false);
        let mut best = [Duration::MAX; 3];
        in_time(|n| {
            let seq = n * 4;
            look_now(&t, &go, seq);
            let mut held = ask_later(&go, &format!("?since={seq}"));
            sleep(GAP / 10);
            let paths = ["mirror/frame", "mirror/frame?since=2", "mirror"];
            for (best, path) in best.iter_mut().zip(paths) {
                let asked = Instant::now();
                assert_eq!(get(&go, path).status, 200);
                *best = asked.elapsed().min(*best);
            }
            assert_eq!(read_answer(&mut held).status, 204);
            best.iter().all(|d| *d < GAP / 3)
        });
    }

    // More than there are threads.
    #[test]
    fn many_viewers_wait_without_a_thread() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let go = start(&t, false);
        in_time(|n| {
            let seq = n * 10;
            let looked = look_now(&t, &go, seq);
            let before = of_process(&go, "status", "Threads:");
            let since = format!("?since={seq}");
            let mut held: Vec<_> = (0..40).map(|_| ask_later(&go, &since)).collect();
            sleep(GAP / 4);
            let threads = of_process(&go, "status", "Threads:");
            send(&t, seq + 4, Some(&picture(seq as usize + 4)));
            let late = looked.elapsed() >= GAP;
            let answers: Vec<_> = held.iter_mut().map(read_answer).collect();
            if late {
                return false;
            }
            assert!(threads <= before, "{threads} {before}");
            for a in &answers {
                assert_eq!((a.status, a.number()), (200, seq + 4));
                assert!(a.body == answers[0].body);
            }
            true
        });
    }

    #[test]
    fn nobody_looks_for_a_viewer_who_has_gone() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let go = start(&t, false);
        for gone in [false, true] {
            in_time(|n| {
                let seq = n * 10 + 1000 * gone as u32;
                let looked = look_now(&t, &go, seq);
                let line = ask_later(&go, &format!("?since={seq}"));
                sleep(GAP / 4);
                let line = (!gone).then_some(line);
                send(&t, seq + 4, Some(&picture(seq as usize + 4)));
                let late = looked.elapsed() >= GAP;
                sleep(GAP * 2);
                // the number says when the picture was seen first
                send(&t, seq + 6, None);
                let number = get(&go, "mirror/frame").number();
                drop(line);
                if late {
                    return false;
                }
                let want = if gone { seq + 6 } else { seq + 4 };
                assert_eq!(number, want, "gone: {gone}");
                true
            });
        }
    }

    #[test]
    fn the_end_waits_for_no_viewer() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        in_time(|_| {
            let mut go = start(&t, false);
            get(&go, "mirror/frame");
            let _held: Vec<_> = (0..10).map(|_| ask_later(&go, "?since=2")).collect();
            sleep(GAP / 10);
            let end = Instant::now();
            go.link = None;
            assert_eq!(go.want_end(Duration::from_secs(1)).code(), Some(0));
            end.elapsed() < GAP / 2
        });
    }

    // Else a viewer stops the whole part, Files too.
    #[test]
    fn others_are_served_while_we_encode() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        put_framebuf(&t, 0, &picture(1));
        let go = start(&t, false);
        for path in ["mirror/frame", "screenshot"] {
            in_time(|n| {
                send(&t, n * 2 + 2, Some(&picture(n as usize)));
                sleep(GAP);
                let mut line = go.connect();
                let done = AtomicBool::new(false);
                let mut served = 0;
                std::thread::scope(|s| {
                    s.spawn(|| {
                        assert_eq!(ask_on(&mut line, "GET", path).status, 200);
                        done.store(true, SeqCst);
                    });
                    while !done.load(SeqCst) {
                        assert_eq!(go.get("/ping").0, 200);
                        served += 1;
                    }
                });
                served > 5 // one before it began, one or two after it
            });
        }
    }

    #[test]
    fn nothing_is_locked_while_we_wait_for_a_thread() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        put_framebuf(&t, 0, &picture(1));
        in_time(|n| {
            send(&t, n * 4, Some(&picture(1)));
            let (begin, go) = (Instant::now(), start(&t, false));
            get(&go, "mirror/frame");
            send(&t, n * 4 + 2, Some(&picture(2)));
            sleep(GAP);
            assert_eq!(get(&go, "busy").status, 200);
            let busy = Instant::now();
            let mut new = ask_later(&go, "");
            let mut shot = go.connect();
            write!(
                shot,
                "GET /api/display/screenshot HTTP/1.1\r\nHost: push\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            sleep(GAP / 4);
            let page = get(&go, "mirror"); // needs no thread
            let (took, late) = (busy.elapsed(), begin.elapsed() >= LOOK); // then it needs one
            let new = read_answer(&mut new);
            assert_eq!((new.status, new.number()), (200, n * 4 + 2));
            assert_eq!(read_answer(&mut shot).status, 200);
            assert_eq!(page.status, 200);
            !late && took < BUSY / 2
        });
    }

    // The timer runs out before there is a buffer.
    #[test]
    fn buffers_go_also_after_a_long_wait_for_a_thread() {
        let t = Folder::new();
        put_framebuf(&t, 0, &picture(1));
        in_time(|_| {
            let go = start(&t, false);
            let memory = || of_process(&go, "status", "RssAnon:");
            get(&go, "busy"); // twice: new threads take memory too
            assert_eq!(get(&go, "screenshot").status, 200);
            sleep(KEEP * 3 / 2);
            let begin = Instant::now();
            get(&go, "busy");
            assert_eq!(get(&go, "screenshot").status, 200);
            let used = memory();
            let late = begin.elapsed() >= BUSY + KEEP; // gone already
            let since = Instant::now();
            // after 10 s idle threads go
            while !late && memory() + 300 > used {
                assert!(since.elapsed() < KEEP * 3);
                sleep(KEEP / 10);
            }
            !late
        });
    }

    // A mix is never kept: the next one reads again.
    #[test]
    fn a_screenshot_after_a_mix_is_whole() {
        let t = Folder::new();
        put(
            &t,
            "framebuf",
            [0x5055_5348, 1, 2, 1],
            &[&picture(1), &picture(2)],
        );
        let go = start(&t, false);
        shows(&get(&go, "screenshot").body, &picture(1), 1);
        let file = fs::File::options()
            .write(true)
            .open(t.0.join("framebuf"))
            .unwrap();
        file.write_all_at(&picture(2)[..], 16).unwrap();
        shows(&get(&go, "screenshot").body, &picture(2), 1);
    }

    #[test]
    fn ten_viewers_get_the_same_picture() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        put_framebuf(&t, 1, &picture(2));
        let go = start(&t, false);
        for path in ["mirror/frame", "screenshot"] {
            let mut lines: Vec<_> = (0..10).map(|_| go.connect()).collect();
            let answers: Vec<_> = std::thread::scope(|s| {
                let all: Vec<_> = (lines.iter_mut())
                    .map(|line| s.spawn(|| ask_on(line, "GET", path)))
                    .collect();
                all.into_iter().map(|a| a.join().unwrap()).collect()
            });
            assert_eq!(answers[0].status, 200);
            assert!(answers.iter().all(|a| a.body == answers[0].body), "{path}");
        }
    }

    #[test]
    fn screenshot_of_what_we_drew() {
        let t = Folder::new();
        let go = start(&t, false);
        get(&go, "screenshot").refused(503, NO_HOOK);
        assert!(!t.0.join("framebuf").exists());
        drop(go);
        put_framebuf(&t, 2, &picture(1));
        let go = start(&t, false);
        for method in ["GET", "POST"] {
            let shot = ask_on(&mut go.connect(), method, "screenshot");
            assert_eq!(shot.status, 200);
            for line in [
                "content-type: image/png\r\n",
                "content-disposition: attachment; filename=\"push-screenshot.png\"\r\n",
                "x-display-mode: 2\r\n",
            ] {
                assert!(shot.head.contains(line), "{}", shot.head);
            }
            shows(&shot.body, &picture(1), 1);
        }
        let bytes = fs::read(t.0.join("framebuf")).unwrap();
        assert_eq!(
            bytes[8..16],
            [2, 0, 0, 0, 1, 0, 0, 0],
            "mode or number changed"
        );
    }

    #[test]
    fn mirror_page_and_wrong_methods() {
        let t = Folder::new();
        let go = start(&t, false);
        get(&go, "mirror").refused(503, NO_MIRROR);
        get(&go, "mirror/frame").refused(503, NO_MIRROR);
        for path in ["mirror", "mirror/frame"] {
            ask_on(&mut go.connect(), "POST", path).refused(405, "GET only");
            assert_eq!(ask_on(&mut go.connect(), "HEAD", path).status, 405);
        }
        put_mirror(&t, 2, &picture(1));
        sleep(LOOK); // one try in 5 s
        let page = get(&go, "mirror");
        assert_eq!((page.status, &page.body[..]), (200, PAGE.as_bytes()));
        assert!(
            page.head
                .contains("content-type: text/html; charset=utf-8\r\n")
        );
    }

    // Push Display was installed anew. A viewer asks all the time, so the last picture is still there.
    #[test]
    fn new_files_are_found() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let go = start(&t, false);
        let mut since = frame(&go, "").number();
        // the same number, and the one that a new file begins with
        for (n, seq) in [(2, 2), (3, 0)] {
            put_mirror(&t, seq, &picture(n));
            let begin = Instant::now();
            let new = loop {
                let answer = frame(&go, &format!("?since={since}"));
                if answer.status == 200 {
                    break answer;
                }
                assert!(begin.elapsed() < LOOK * 2, "{n}");
            };
            shows(&new.body, &picture(n), 2);
            assert_ne!(new.number(), since);
            since = new.number();
        }
    }

    // Nobody asks for the mirror.
    #[test]
    fn a_screenshot_finds_a_new_file() {
        let t = Folder::new();
        put_framebuf(&t, 0, &picture(1));
        let go = start(&t, false);
        shows(&get(&go, "screenshot").body, &picture(1), 1);
        put_framebuf(&t, 0, &picture(3));
        sleep(LOOK);
        shows(&get(&go, "screenshot").body, &picture(3), 1);
    }

    fn of_process(go: &Go, file: &str, key: &str) -> u64 {
        let text = fs::read_to_string(format!("/proc/{}/{file}", go.child.id())).unwrap();
        let line = text.lines().find_map(|l| l.strip_prefix(key));
        let number = line
            .unwrap_or_else(|| panic!("no {key}"))
            .split_whitespace()
            .next();
        number.unwrap().parse().unwrap()
    }

    #[test]
    fn a_quiet_start_opens_no_file_of_the_hook() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        put_framebuf(&t, 0, &picture(1));
        let go = start(&t, true);
        for _ in 0..2 {
            get(&go, "mirror").refused(503, QUIET);
            get(&go, "mirror/frame").refused(503, QUIET);
            get(&go, "screenshot").refused(503, NO_HOOK);
            ask_on(&mut go.connect(), "POST", "mirror").refused(405, "GET only");
        }
        // opened once is enough: atime shows it only on some disks, a mapping would stay
        let maps = fs::read_to_string(format!("/proc/{}/maps", go.child.id())).unwrap();
        assert!(
            !maps.contains("/mirror") && !maps.contains("/framebuf"),
            "{maps}"
        );
        go.send(r#"{"quiet":false}"#, &[]);
        // no wait of 5 s: nobody has tried before
        until("not quiet", || get(&go, "mirror").status == 200);
        assert_eq!(get(&go, "mirror/frame").status, 200);
        assert_eq!(get(&go, "screenshot").status, 200);
    }

    // The frame alone is 320 KB.
    #[test]
    fn buffers_go_after_the_last_viewer() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let go = start(&t, false);
        let memory = || of_process(&go, "status", "RssAnon:");
        in_time(|_| {
            for _ in 0..8 {
                assert_eq!(frame(&go, "").number(), 2); // longer than KEEP: they stay while somebody asks
            }
            let begin = Instant::now();
            assert_eq!(get(&go, "mirror/frame").number(), 2);
            let used = memory();
            let late = begin.elapsed() >= KEEP; // gone already
            if !late {
                until("320 KB less", || memory() + 320 <= used);
            }
            !late
        });
        // same picture for the viewer who comes back, sent again meanwhile
        send(&t, 4, None);
        assert_eq!(frame(&go, "?since=2").status, 204);
        assert_eq!(frame(&go, "").number(), 2);
        shows(&frame(&go, "").body, &picture(1), 2);

        // no viewer: nothing wakes up
        in_time(|_| {
            sleep(KEEP * 2);
            let wakes = || of_process(&go, "status", "voluntary_ctxt_switches:");
            let before = wakes();
            sleep(KEEP * 3);
            wakes() == before
        });
    }

    // Push3 died in the middle of a frame. Whoever watched before still has the last whole one.
    #[test]
    fn half_a_frame_for_ever() {
        let t = Folder::new();
        put_mirror(&t, 2, &picture(1));
        let go = start(&t, false);
        in_time(|n| {
            send(&t, n * 2, None);
            let begin = Instant::now();
            assert_eq!(frame(&go, "").status, 200);
            send(&t, n * 2 + 1, None);
            let last = frame(&go, "").status;
            let late = begin.elapsed() >= KEEP;
            assert!(late || last == 200);
            !late
        });
        sleep(KEEP * 3);
        frame(&go, "").refused(503, "no mirror frame yet");
    }
}
