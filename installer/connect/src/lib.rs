//! Finds a Push, pairs with it, and works on it over SSH. No window here, so tests can use it.
//! Pairing is what Ableton's own pages push.local/pair and /ssh do. See plans/2026-12-25-installer-app-design.md.

mod key;
mod link;
mod pair;
mod setup;
mod sign_in;

pub use key::Keys;
pub use link::{Link, Said};
pub use pair::{Code, Pairing};
pub use setup::{Release, Setup, Work, follow};
pub use sign_in::{MANAGER, SignIn, sign_ins};

/// Name of each Push in the local network.
pub const HOST: &str = "push.local";

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// Nothing answers at this address.
    NotFound,
    /// Something answers, but not as a Push that we know.
    NotAPush(String),
    /// The Push does not know this computer, or not any more.
    NotPaired,
    /// It shows another key than the last time. Only the user can say yes: `Keys::trust`.
    /// `first`: we have seen none yet.
    NewKey { seen: String, first: bool },
    /// The connection ended in the middle.
    Cut(String),
    /// It works already, for this computer or another one.
    Busy,
    /// The Push says why not.
    Push(String),
    /// This computer: the folder of the app.
    Folder(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::NotFound => write!(f, "No Push found. Is it on, and in the same network?"),
            Error::NotAPush(why) => write!(f, "This does not answer like a Push: {why}"),
            Error::NotPaired => write!(f, "This computer is not paired with the Push."),
            Error::NewKey { first: true, .. } => write!(f, "The Push is new to this computer."),
            Error::NewKey { .. } => write!(
                f,
                "The Push shows another key than the last time. That is normal after an AbletonOS update."
            ),
            Error::Cut(why) => write!(f, "The connection to the Push was lost: {why}"),
            Error::Busy => write!(f, "Another install or uninstall is running on this Push."),
            Error::Push(why) => write!(f, "{why}"),
            Error::Folder(why) => write!(f, "The app cannot use its own folder: {why}"),
        }
    }
}

impl std::error::Error for Error {}
