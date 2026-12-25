//! /api/display/*: the screen for hacks and the web page, and what Go asks of our screen.

use super::http::{Answered, Asked, Fields, away, bad, conflict, json_answer, route, wrong};
use super::{LIVE, OURS, Push};
use crate::web::{Refused, work};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use png::ColorType;
use push_draw::{Canvas, FRAME_H, FRAME_W, Frame, Rgba, encode_fit, new_frame};
use push_screen::Pass;
use serde_json::json;
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

/// Of an uploaded picture, with the form around it.
const MOST: usize = 32 << 20;
const TAKEN: &str = "the screen belongs to someone else now";

pub fn routes(p: &Arc<Push>) -> Router {
    let mut all = Router::new();
    all = route(all, p, "/api/display/status", 0, status);
    all = route(all, p, "/api/display/mode", 4 << 10, mode);
    all = route(all, p, "/api/display/direct", 4 << 10, direct);
    all = route(all, p, "/api/display/frame", size_of::<Frame>(), frame);
    all = route(all, p, "/inside/release", 0, release);
    let (image_of, pin_of) = (p.clone(), p.clone());
    all.route(
        "/api/display/image",
        any(async move |r: Request| image(image_of, r).await).layer(DefaultBodyLimit::max(MOST)),
    )
    .route(
        "/inside/pin",
        any(async move |body: Bytes| pin(pin_of, body).await),
    )
}

fn status(p: &Arc<Push>, _: Asked) -> Answered {
    let (mode, direct) = (p.mode(), p.direct());
    Ok(json_answer(&json!({
        "connected": p.screen.connected() || direct,
        "direct": direct,
        "mode": mode,
        "frame_seq": p.screen.frame_seq(),
        "width": FRAME_W,
        "height": FRAME_H,
    })))
}

const NO_JSON: &str = "invalid JSON body";

fn mode(p: &Arc<Push>, r: Asked) -> Answered {
    let f = r.fields(NO_JSON)?;
    let mode = f.int("mode").ok().and_then(|m| u32::try_from(m).ok());
    let mode = mode.ok_or_else(|| bad(NO_JSON))?;
    if mode > OURS {
        return Err(bad("mode must be 0 (off), 1 (bar) or 2 (custom)"));
    }
    p.surface().may_take(r.app()).map_err(conflict)?;
    if mode == OURS && p.mode() != OURS {
        // what stood there is old
        if let Err(e) = p.write(&new_frame()) {
            super::log!("display: clear to black: {e}");
        }
    }
    p.set_mode(mode).map_err(away)?;
    Ok(json_answer(&json!({ "mode": mode })))
}

/// Another program takes the screen, for example from a tab of our list: the list closes, and Push3 gets
/// its buttons when it is back.
fn direct(p: &Arc<Push>, r: Asked) -> Answered {
    if !r.post() {
        return Err(wrong("POST only"));
    }
    let on = r
        .fields(NO_JSON)?
        .yes("enabled")
        .map_err(|_| bad(NO_JSON))?;
    p.set_direct(on).map_err(conflict)?;
    if on {
        if let Some(f) = p.filter() {
            f.set(false, f.pass());
        }
        p.list_stop();
    }
    Ok(json_answer(&json!({"direct": p.direct()})))
}

/// One frame as the shared file has it. Never changes the mode.
fn frame(p: &Arc<Push>, r: Asked) -> Answered {
    r.want_post()?;
    let wrong_size = || {
        let size = size_of::<Frame>();
        let stride = size / FRAME_H / 2;
        bad(format!(
            "want exactly {size} bytes of BGR565 at stride {stride}"
        ))
    };
    let all = r.body.as_deref().ok_or_else(wrong_size)?;
    let frame: &Frame = all.try_into().map_err(|_| wrong_size())?;
    if !p.surface().may_draw(r.app()) {
        return Err(conflict(TAKEN));
    }
    p.write(frame).map_err(away)?;
    Ok(StatusCode::OK.into_response())
}

/// A picture of any size. Never changes the mode.
async fn image(p: Arc<Push>, r: Request) -> Answered {
    let app = r.headers().get(super::http::APP);
    let app = app.and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let form = |e: String| bad(format!("parse form: {e}"));
    let read = Multipart::from_request(r, &()).await;
    let mut parts = read.map_err(|e| form(e.body_text()))?;
    let data = loop {
        match parts.next_field().await.map_err(|e| form(e.body_text()))? {
            None => return Err(bad("image field required")),
            Some(part) if part.name() == Some("image") => {
                break part.bytes().await.map_err(|e| form(e.body_text()))?;
            }
            Some(_) => {}
        }
    };
    work(move || {
        if !p.surface().may_draw(&app) {
            return Err(conflict(TAKEN));
        }
        let (picture, format) = decode(&data).map_err(|e| bad(format!("decode image: {e}")))?;
        let mut frame = new_frame();
        encode_fit(&picture, &mut frame);
        p.write(&frame).map_err(away)?;
        Ok(json_answer(&json!({
            "ok": true,
            "format": format,
            "size": format!("{FRAME_W}x{FRAME_H}"),
            "mode": p.mode(),
        })))
    })
    .await
}

/// PNG or JPEG, and which.
fn decode(data: &[u8]) -> Result<(Canvas, &'static str), String> {
    match data {
        [0xFF, 0xD8, ..] => Ok((jpeg(data)?, "jpeg")),
        [0x89, b'P', b'N', b'G', ..] => Ok((decode_png(data)?, "png")),
        _ => Err("image: unknown format".into()),
    }
}

/// `step` bytes for each pixel.
fn canvas(
    (w, h): (usize, usize),
    all: &[u8],
    step: usize,
    f: impl Fn(&[u8]) -> Rgba,
) -> Result<Canvas, String> {
    let mut c = Canvas::new(w, h);
    if c.pixels().len() != w * h || c.pixels().is_empty() {
        return Err("too large".into());
    }
    for (to, from) in c.pixels_mut().iter_mut().zip(all.chunks_exact(step)) {
        *to = f(from);
    }
    Ok(c)
}

const fn solid(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r, g, b, a: 255 }
}

pub fn decode_png(data: &[u8]) -> Result<Canvas, String> {
    let limits = png::Limits { bytes: 128 << 20 };
    let mut reader = png::Decoder::new_with_limits(Cursor::new(data), limits);
    reader.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = reader.read_info().map_err(|e| e.to_string())?;
    let info = reader.info();
    let size = (info.width as usize, info.height as usize);
    if size.0.saturating_mul(size.1) > Canvas::MAX_PIXELS {
        return Err("too large".into());
    }
    let mut all = vec![0; reader.output_buffer_size().ok_or("too large")?];
    let info = reader.next_frame(&mut all).map_err(|e| e.to_string())?;
    match info.color_type {
        ColorType::Rgba => canvas(size, &all, 4, |p| Rgba {
            a: p[3],
            ..solid(p[0], p[1], p[2])
        }),
        ColorType::GrayscaleAlpha => canvas(size, &all, 2, |p| Rgba {
            a: p[1],
            ..solid(p[0], p[0], p[0])
        }),
        ColorType::Rgb => canvas(size, &all, 3, |p| solid(p[0], p[1], p[2])),
        _ => canvas(size, &all, 1, |p| solid(p[0], p[0], p[0])),
    }
}

fn jpeg(data: &[u8]) -> Result<Canvas, String> {
    use jpeg_decoder::{Decoder, PixelFormat};
    let mut decoder = Decoder::new(data);
    decoder.read_info().map_err(|e| e.to_string())?;
    let info = decoder.info().ok_or("no size")?;
    let size = (usize::from(info.width), usize::from(info.height));
    if size.0 * size.1 > Canvas::MAX_PIXELS {
        return Err("too large".into());
    }
    let all = decoder.decode().map_err(|e| e.to_string())?;
    match info.pixel_format {
        PixelFormat::L8 => canvas(size, &all, 1, |p| solid(p[0], p[0], p[0])),
        PixelFormat::RGB24 => canvas(size, &all, 3, |p| solid(p[0], p[1], p[2])),
        PixelFormat::L16 | PixelFormat::CMYK32 => Err("unsupported JPEG colors".into()),
    }
}

// ---- for Go

/// The PIN of the web page. The answer comes when it is out of the picture. No lines: take it away now.
async fn pin(p: Arc<Push>, body: Bytes) -> Answered {
    let wish = Fields::read(&body).ok_or_else(|| bad("bad JSON"))?;
    let lines = wish.list("lines", |v| {
        let f = Fields::of(v.clone())?;
        Some((f.text("text").ok()?, f.int("scale").ok()? as i32))
    })?;
    let done: Response = StatusCode::OK.into_response();
    if lines.is_empty() {
        work(move || {
            p.osd.pin_away();
            Ok::<_, Refused>(())
        })
        .await?;
        return Ok(done);
    }
    let seconds = wish.int("seconds")?.clamp(1, 600);
    if p.mode() > OURS || !p.screen.connected() {
        return Err(away("the screen of the Push does not answer"));
    }
    let (send, wait) = tokio::sync::oneshot::channel();
    p.osd
        .show(lines, Duration::from_secs(seconds as u64), Some(send));
    let _ = wait.await; // it is never sent, only dropped
    Ok(done)
}

/// Live gets its screen and buttons: it restarts, or a new Push Manager comes.
fn release(p: &Arc<Push>, _: Asked) -> Answered {
    p.make_way();
    Ok(StatusCode::OK.into_response())
}

impl Push {
    /// Before Live restarts.
    pub(super) fn make_way(&self) {
        self.set_filter(false, Pass::default());
        self.list_stop();
        if self.mode() != LIVE
            && let Err(e) = self.set_mode(LIVE)
        {
            super::log!("display: give the screen back: {e}");
        }
    }
}
