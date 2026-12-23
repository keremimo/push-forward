//! an answer before the whole body has come, as 403 or 413. without care the connection closes while
//! Go still writes: Go sees "broken pipe" and not the answer.

use axum::body::{Body, Bytes, HttpBody};
use axum::http::header::{CONNECTION, EXPECT};
use axum::http::{HeaderValue, Request};
use axum::response::Response;
use hyper::body::{Frame, SizeHint};
use rustix::net::{Shutdown, shutdown};
use std::future::poll_fn;
use std::io::ErrorKind;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::Duration;
use tokio::net::UnixStream;
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

/// Read and dropped at most, before the answer and again after it.
const MOST: usize = 256 << 10;
/// Before the answer: what has come already. Then the connection can be used again.
const BEFORE: Duration = Duration::from_millis(50);
/// After the answer, for Go to read it and to close.
const AFTER: Duration = Duration::from_secs(1);

/// Where the body of a request is.
enum Now {
    /// Handler has it.
    Used,
    Ended,
    /// Handler dropped it before its end.
    Back(Body),
}

/// The body that the handler gets.
struct Lent {
    body: Body,
    ended: bool,
    now: Arc<Mutex<Now>>,
}

impl HttpBody for Lent {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let piece = ready!(Pin::new(&mut self.body).poll_frame(cx));
        self.ended |= piece.is_none();
        Poll::Ready(piece)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        let body = std::mem::take(&mut self.body);
        *self.now.lock().unwrap() = if self.ended || body.is_end_stream() {
            Now::Ended
        } else {
            Now::Back(body)
        };
    }
}

/// Answers the request. If its body has not ended then and does not end right away, the answer says
/// `Connection: close`, so that Go sends no other request on it.
pub async fn answer<F: Future<Output = Response>>(
    request: Request<Body>,
    handler: impl FnOnce(Request<Body>) -> F,
) -> Response {
    if request.body().is_end_stream() {
        return handler(request).await;
    }
    let waits = request.headers().contains_key(EXPECT); // reading would ask for the body
    let now = Arc::new(Mutex::new(Now::Used));
    let request = request.map(|body| {
        Body::new(Lent {
            body,
            ended: false,
            now: now.clone(),
        })
    });
    let mut answer = handler(request).await;
    let state = std::mem::replace(&mut *now.lock().unwrap(), Now::Used);
    let ended = match state {
        Now::Ended => true,
        Now::Back(body) if !waits => timeout(BEFORE, drop_rest(body)).await == Ok(true),
        Now::Back(_) | Now::Used => false,
    };
    if !ended {
        let close = HeaderValue::from_static("close");
        answer.headers_mut().insert(CONNECTION, close);
    }
    answer
}

/// True: that was all of it.
async fn drop_rest(mut body: Body) -> bool {
    let mut n = 0;
    while n < MOST {
        match poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
            Some(Ok(piece)) => n += piece.data_ref().map_or(0, Bytes::len),
            Some(Err(_)) => return false,
            None => return true,
        }
    }
    false
}

/// hyper is done. Says so to Go, and closes only when Go has closed or after a while: closing with
/// unread bytes breaks Go's writing. So a big rest just waits there, unread.
pub async fn close(stream: UnixStream) {
    let _ = shutdown(&stream, Shutdown::Write);
    let end = Instant::now() + AFTER;
    let mut n = 0;
    while n < MOST {
        // waits without a buffer
        if !matches!(timeout_at(end, stream.readable()).await, Ok(Ok(()))) {
            return;
        }
        match stream.try_read(&mut vec![0; 16 << 10]) {
            Ok(0) => return, // Go has closed
            Ok(got) => n += got,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(_) => return,
        }
    }
    sleep_until(end).await;
}
