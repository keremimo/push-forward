//! /api/pluginracks: a rack in Push's browser and a parameter file for each plugin.
#![allow(dead_code, unused_variables)] // Task 7

mod configs;
mod list;
mod params;
mod render;
mod sync;

use crate::owner::Owner;
use crate::web::Refused;
use axum::Router;
use std::sync::Arc;

/// All routes are here. false: Go answers them.
pub const READY: bool = false;

pub fn routes(racks: Arc<Racks>) -> Router {
    Router::new()
}

pub struct Racks {
    owner: Owner,
}

impl Racks {
    /// Reads nothing yet: the files can still belong to another one.
    pub fn new(owner: Owner) -> Arc<Racks> {
        Arc::new(Racks { owner })
    }

    /// The files are ours now: the timer begins. Called once, by the start of the owner.
    pub fn begin(self: &Arc<Self>) {
        todo!("Task 7")
    }

    /// For a job, as POST does it: saves the switch and starts the run for it. Does not wait for the
    /// run. Asks for no turn: a job has it.
    pub fn switch(self: &Arc<Self>, on: bool) -> Result<(), Refused> {
        todo!("Task 7")
    }

    pub fn is_on(&self) -> bool {
        todo!("Task 7")
    }
}
