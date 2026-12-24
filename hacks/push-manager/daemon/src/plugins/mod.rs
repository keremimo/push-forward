//! /api/plugins: installs plugins with their presets.
#![allow(dead_code, unused_variables)] // Tasks 6 and 8

mod add;
mod apply;
mod bundles;
mod disk;
mod fetch;
mod helper;
mod install;
mod job;
mod packs;
mod recipe;
mod rows;
mod state;
mod store;
mod upload;

use crate::live::Live;
use crate::owner::Owner;
use crate::racks::Racks;
use axum::Router;
use std::sync::Arc;

/// All routes are here. false: Go answers them.
pub const READY: bool = false;

/// Also begins the start of the owner on a thread of its own, if `hello.owns` says so.
pub fn routes(owner: Owner, live: Arc<Live>, racks: Arc<Racks>) -> Router {
    Router::new()
}
