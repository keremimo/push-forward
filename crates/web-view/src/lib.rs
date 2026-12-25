//! Some Windows plugins show their window as a web page, with Microsoft's WebView2. The Push has no
//! browser. This library stands where WebView2 would be and gives the page to the user's own browser,
//! over HTTP. Push Manager is between them, see daemon/src/plugins/window/web.rs.
//!
//!     PUSH_HACK_VIEW   a file, as path of the Push. We write there where the page is, see announce.rs
//!
//! `unsafe` only in com.rs, win.rs and view.rs.

pub mod announce;
pub mod http;
pub mod page;

#[cfg(windows)]
#[allow(clippy::missing_safety_doc)]
mod com;
#[cfg(windows)]
mod serve;
#[cfg(windows)]
mod slots;
#[cfg(windows)]
mod view;
#[cfg(windows)]
mod win;
