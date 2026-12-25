//! Requests of this slice, read as Go's encoding/json reads them, and their answers.

use super::Push;
use crate::query::Query;
use crate::web::{Refused, work};
use axum::Router;
use axum::body::to_bytes;
use axum::extract::Request;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use axum::routing::any;
use serde_json::{Map, Value};
use std::sync::Arc;

pub use crate::system::json_answer;

pub type Answered = Result<Response, Refused>;

/// All of a request.
pub struct Asked {
    pub method: Method,
    pub query: Query,
    pub headers: HeaderMap,
    /// None: longer than the route takes.
    pub body: Option<Vec<u8>>,
}

/// Header with the name of the app that a frame or a call comes from.
pub const APP: &str = "x-push-hack-app";

impl Asked {
    pub fn get(&self) -> bool {
        self.method == Method::GET
    }

    pub fn post(&self) -> bool {
        self.method == Method::POST
    }

    pub fn delete(&self) -> bool {
        self.method == Method::DELETE
    }

    pub fn want_post(&self) -> Result<(), Refused> {
        self.post()
            .then_some(())
            .ok_or_else(|| wrong("POST required"))
    }

    pub fn app(&self) -> &str {
        self.headers
            .get(APP)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }

    /// Err: `text`, 400.
    pub fn fields(&self, text: &str) -> Result<Fields, Refused> {
        let body = self.body.as_deref();
        body.and_then(Fields::read)
            .ok_or_else(|| Refused::new(StatusCode::BAD_REQUEST, text))
    }

    pub fn word(&self, key: &str) -> String {
        crate::query::text(self.query.get(key))
    }
}

pub fn bad(text: impl Into<String>) -> Refused {
    Refused::new(StatusCode::BAD_REQUEST, text)
}

pub fn wrong(text: &str) -> Refused {
    Refused::new(StatusCode::METHOD_NOT_ALLOWED, text)
}

pub fn conflict(text: impl Into<String>) -> Refused {
    Refused::new(StatusCode::CONFLICT, text)
}

pub fn away(text: impl Into<String>) -> Refused {
    Refused::new(StatusCode::SERVICE_UNAVAILABLE, text)
}

pub fn failed(text: impl Into<String>) -> Refused {
    Refused::new(StatusCode::INTERNAL_SERVER_ERROR, text)
}

/// Runs on a thread of `web::work`, with the whole body, at most `most` bytes.
pub fn route(
    routes: Router,
    p: &Arc<Push>,
    path: &str,
    most: usize,
    f: fn(&Arc<Push>, Asked) -> Answered,
) -> Router {
    let p = p.clone();
    routes.route(
        path,
        any(async move |request: Request| {
            let (head, body) = request.into_parts();
            let asked = Asked {
                method: head.method,
                query: Query::new(head.uri.query()),
                headers: head.headers,
                body: to_bytes(body, most).await.ok().map(Vec::from),
            };
            work(move || f(&p, asked)).await
        }),
    )
}

/// A JSON object, as a Go struct takes it: large and small letters are the same, a key that is missing or
/// null is nothing, and what stands behind the object does not matter.
pub struct Fields(Map<String, Value>);

/// The value has another type.
pub struct Type;

impl Fields {
    pub fn read(body: &[u8]) -> Option<Fields> {
        let mut all = serde_json::Deserializer::from_slice(body).into_iter();
        Fields::of(all.next()?.ok()?)
    }

    pub fn of(value: Value) -> Option<Fields> {
        match value {
            Value::Object(all) => Some(Fields(all)),
            Value::Null => Some(Fields(Map::new())),
            _ => None,
        }
    }

    /// None: not there, or null.
    pub fn any(&self, key: &str) -> Option<&Value> {
        let found = self.0.iter().rfind(|(k, _)| k.eq_ignore_ascii_case(key));
        found.map(|(_, v)| v).filter(|v| !v.is_null())
    }

    fn typed<T>(&self, key: &str, f: impl Fn(&Value) -> Option<T>) -> Result<Option<T>, Type> {
        self.any(key).map(|v| f(v).ok_or(Type)).transpose()
    }

    pub fn number(&self, key: &str) -> Result<Option<i64>, Type> {
        self.typed(key, Value::as_i64)
    }

    /// 0: not there.
    pub fn int(&self, key: &str) -> Result<i64, Type> {
        Ok(self.number(key)?.unwrap_or(0))
    }

    pub fn byte(&self, key: &str) -> Result<u8, Type> {
        self.int(key)?.try_into().map_err(|_| Type)
    }

    pub fn yes(&self, key: &str) -> Result<bool, Type> {
        Ok(self.typed(key, Value::as_bool)?.unwrap_or(false))
    }

    pub fn text(&self, key: &str) -> Result<String, Type> {
        Ok(self
            .typed(key, |v| v.as_str().map(String::from))?
            .unwrap_or_default())
    }

    pub fn list<T>(&self, key: &str, f: impl Fn(&Value) -> Option<T>) -> Result<Vec<T>, Type> {
        let list = |v: &Value| v.as_array()?.iter().map(&f).collect();
        Ok(self.typed(key, list)?.unwrap_or_default())
    }
}

/// 400 with "bad JSON".
impl From<Type> for Refused {
    fn from(_: Type) -> Refused {
        bad("bad JSON")
    }
}
