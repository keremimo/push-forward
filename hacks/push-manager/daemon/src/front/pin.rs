//! A PIN is on the Push's screen. Everybody in the network can read the screen, so the pictures of it wait
//! until the PIN is gone. Hacks on the Push itself still see it.

use crate::folders::answer;
use crate::web::{App, Refused};
use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::Request;
use axum::http::header::RETRY_AFTER;
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::{Next, from_fn};
use axum::response::Response;
use hyper::body::{Frame, SizeHint};
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

const HIDDEN: &str = "The Push shows a PIN now, so its screen cannot be read.";
const NO_SCREEN: &str =
    "The screen of the Push is not ready, so it cannot show a PIN. Try again when Live runs.";

#[derive(Clone, Default)]
pub struct Shown(Arc<Mutex<Now>>);

#[derive(Default)]
struct Now {
    until: Option<Instant>,
    /// PINs so far.
    count: u64,
}

impl Shown {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Before it is drawn. Longer than the PIN itself: `off` ends it. Gives its number.
    pub fn on(&self, time: Duration) -> u64 {
        let mut now = self.now();
        now.count += 1;
        now.until = Some(Instant::now() + time + Duration::from_secs(5));
        now.count
    }

    /// It is in no picture any more. Not when there is a new one.
    pub fn off(&self, number: u64) {
        let mut now = self.now();
        if now.count == number {
            now.until = None;
        }
    }

    fn count(&self) -> u64 {
        self.now().count
    }

    /// A PIN is there, or was since `count`.
    fn seen(&self, count: u64) -> bool {
        let now = self.now();
        now.count != count || now.until.is_some_and(|until| Instant::now() < until)
    }
}

/// Around the routes of the picture. A request can wait for a picture, and the PIN comes meanwhile: so
/// it is asked again before the answer, and before each piece of it.
pub fn hides(shown: Shown, routes: Router) -> Router {
    routes.layer(from_fn(move |request: Request, next: Next| {
        let shown = shown.clone();
        async move {
            let count = shown.count();
            if shown.seen(count) {
                return refused();
            }
            let answer = next.run(request).await;
            if shown.seen(count) {
                return refused();
            }
            answer.map(|body| Body::new(Guarded { body, shown, count }))
        }
    }))
}

fn refused() -> Response {
    let mut no = answer(Err(Refused::new(StatusCode::CONFLICT, HIDDEN)));
    no.headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from_static("5"));
    no
}

struct Guarded {
    body: Body,
    shown: Shown,
    count: u64,
}

impl HttpBody for Guarded {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        if self.shown.seen(self.count) {
            let why = io::Error::other("the screen shows a PIN"); // the rest never comes
            return Poll::Ready(Some(Err(axum::Error::new(why))));
        }
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// No PIN that nobody can see.
pub fn needs_screen(app: &Arc<App>, routes: Router) -> Router {
    let app = app.clone();
    routes.layer(from_fn(move |request: Request, next: Next| {
        let app = app.clone();
        async move {
            let asks = request.uri().path() == "/api/plugins/window/pin";
            if asks && request.method() == Method::POST && !app.has_screen() {
                return answer(Err(Refused::new(StatusCode::CONFLICT, NO_SCREEN)));
            }
            next.run(request).await
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::part::Part;
    use axum::routing::any;

    #[test]
    fn no_picture_while_a_pin_is_there() {
        let shown = Shown::default();
        let ask = |routes| {
            let request = Request::get("/p").body(Body::empty()).unwrap();
            let answer = Part::ask(hides(shown.clone(), routes), request);
            (
                answer.status().as_u16(),
                answer.headers().get("retry-after").is_some(),
            )
        };
        let plain = || Router::new().route("/p", any(async || "picture"));
        assert_eq!(ask(plain()), (200, false));
        let first = shown.on(Duration::from_secs(9));
        assert_eq!(ask(plain()), (409, true));
        let second = shown.on(Duration::from_secs(9));
        shown.off(first);
        assert_eq!(ask(plain()), (409, true));
        shown.off(second);
        assert_eq!(ask(plain()), (200, false));
        // it comes and goes while the picture is made
        let quick = shown.clone();
        let slow = any(async move || {
            quick.off(quick.on(Duration::ZERO));
            "picture"
        });
        assert_eq!(ask(Router::new().route("/p", slow)), (409, true));
    }
}
