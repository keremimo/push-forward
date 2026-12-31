//! What every add-on in Rust needs: the session with Push Hack Home, pictures, buttons and lights, and the line to Live.
//!
//! [`run`] does all of it for an [`App`]. An add-on that needs something else takes the parts.

pub mod harmony;
pub mod home;
pub mod http;
pub mod live;
#[path = "../../../hacks/push-manager/daemon/src/names.rs"]
mod names; // the same as Push Manager and Push Catalog
mod run;
mod screen;
pub mod script;
pub mod store;
pub mod web;
#[cfg(unix)]
pub mod window;

pub use live::LiveMsg;
pub use run::{App, Config, Light, News, Out, To, Wake, run};

#[cfg(test)]
mod net_tests;
