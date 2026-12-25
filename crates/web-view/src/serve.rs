//! The page of one view, over HTTP on this computer only. Who asks must know the key: Push Manager.
//!
//!     GET  /__push/page.js?N   what runs before the page's own scripts
//!     GET  /__push/events?N    from the plugin to the page, as Server-Sent Events
//!     POST /__push/said?N      from the page to the plugin, see page.rs
//!     /__push/at/https/host/.. another place that the plugin serves
//!     anything else            from the plugin itself
//!
//! N: number of the document. One from before a reload is told to stop.

use crate::http::{self, Request, find};
use crate::page::{self, OURS};
use crate::view::{Got, View};
use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(30);
/// So often we look if the browser is still there.
const BEAT: Duration = Duration::from_secs(10);
/// Our threads need little.
const STACK: usize = 256 << 10;
pub const KEY: &str = "x-push-key";
const NOTHING: &str = "<!doctype html><meta charset=utf-8><title>No page</title><body style=\"font:16px sans-serif;margin:2em\">This plugin did not give its page. Use the knobs on the Push.";

pub fn begin(view: Arc<View>, door: TcpListener) {
    let serve = move || {
        for stream in door.incoming() {
            if view.is_closed() {
                return;
            }
            let Ok(stream) = stream else { continue };
            let view = view.clone();
            let one = move || drop(answer(&view, stream));
            let _ = thread::Builder::new().stack_size(STACK).spawn(one);
        }
    };
    let _ = thread::Builder::new().stack_size(STACK).spawn(serve);
}

fn text(kind: &str) -> Vec<(String, String)> {
    vec![("Content-Type".into(), kind.into())]
}

fn answer(view: &Arc<View>, mut stream: TcpStream) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    stream.set_nodelay(true)?;
    let mut request = http::read(&mut stream)?;
    if request.header(KEY) != Some(view.key()) {
        return http::write(&mut stream, 403, &[], b"");
    }
    request
        .headers
        .retain(|(name, _)| !name.eq_ignore_ascii_case(KEY));
    let own = request.path.strip_prefix(OURS).unwrap_or_default();
    let (what, number) = own.split_once('?').unwrap_or((own, ""));
    let number = number.parse::<u64>().unwrap_or(0);
    match what {
        "page.js" => {
            let script = view.script(number);
            let kind = text("text/javascript; charset=utf-8");
            http::write(&mut stream, 200, &kind, script.as_bytes())
        }
        "events" => events(view, stream, number),
        "said" => {
            if request.method == "POST" {
                view.said(number, page::said(&request.body));
            }
            http::write(&mut stream, 204, &[], b"")
        }
        _ => page(view, stream, request),
    }
}

fn page(view: &Arc<View>, mut stream: TcpStream, request: Request) -> io::Result<()> {
    let is_page = request.is_page();
    let document = match is_page {
        true => match view.new_document(&request.path) {
            Some(number) => number,
            None => return http::write(&mut stream, 204, &[], b""), // the browser stays where it is
        },
        false => 0,
    };
    let Some(got) = view.get(request) else {
        return match is_page {
            true => http::write(&mut stream, 404, &text("text/html"), NOTHING.as_bytes()),
            false => http::write(&mut stream, 404, &[], b""),
        };
    };
    let Got {
        status,
        headers,
        mut body,
        origin,
    } = got;
    let kind = find(&headers, "content-type").unwrap_or_default();
    let is = |name: &str| kind.trim_start().to_ascii_lowercase().starts_with(name);
    let is_plain = find(&headers, "content-encoding").is_none();
    if is_plain && (is("text/html") || is("text/css")) {
        body = page::relative(body, &origin);
        if is_page && is("text/html") {
            body = page::with_script(body, document);
        }
    }
    http::write(&mut stream, status, &headers, &body)
}

fn events(view: &Arc<View>, mut stream: TcpStream, number: u64) -> io::Result<()> {
    if !view.is_now(number) {
        return http::write(&mut stream, 204, &[], b""); // a browser does not ask again
    }
    stream.write_all(
        b"HTTP/1.1 200 Page\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n:\n\n",
    )?;
    while let Some(all) = view.wait(number, BEAT) {
        let mut text = String::new();
        for one in &all {
            text.push_str("data: ");
            text.push_str(one);
            text.push_str("\n\n");
        }
        if all.is_empty() {
            text.push_str(":\n\n");
        }
        stream.write_all(text.as_bytes())?;
    }
    Ok(())
}
