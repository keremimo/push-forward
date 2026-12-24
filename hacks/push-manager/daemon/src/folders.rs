//! /api/live/plugin-folders: the user's own folders for plugins.
#![allow(dead_code, unused_variables)] // Task 7

use crate::owner::Owner;
use axum::Router;

/// All routes are here. false: Go answers them.
pub const READY: bool = false;

pub fn routes(owner: Owner) -> Router {
    Router::new()
}
