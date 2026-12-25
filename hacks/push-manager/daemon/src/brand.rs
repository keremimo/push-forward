//! Name, addresses and version of this build. The Makefile gives them from brand.env, VERSION and keys/
//! to scripts/rust-program.sh. The values here are for a plain `cargo build`.

const fn or(set: Option<&'static str>, plain: &'static str) -> &'static str {
    match set {
        Some(text) => text,
        None => plain,
    }
}

/// Release of this program. "dev" never updates.
pub const VERSION: &str = or(option_env!("PUSH_HACK_VERSION"), "dev");
/// Shown to users.
pub const NAME: &str = or(option_env!("PUSH_HACK_NAME"), "dev");
pub const SLUG: &str = or(option_env!("PUSH_HACK_SLUG"), "dev");
/// List of releases. Empty: this build never asks for updates.
pub const UPDATE_URL: &str = or(option_env!("PUSH_HACK_UPDATE_URL"), "");
/// Of our yabridge. Empty: this build has none.
pub const BRIDGE_URL: &str = or(option_env!("PUSH_HACK_BRIDGE_URL"), "");
/// Public keys that updates must be signed with, a space between. Of a bench build: its own.
pub const RELEASE_KEYS: &str = or(option_env!("PUSH_HACK_RELEASE_KEYS"), "");
