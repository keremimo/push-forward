//! state of the Push: roots, stats, unmount, USB input.

use crate::web::App;
use axum::Router;
use std::sync::Arc;

/// All routes are here. false: Go answers them.
pub const READY: bool = false;

pub fn routes(_app: Arc<App>) -> Router {
    Router::new()
}
