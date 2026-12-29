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
/// Shown to users. In a fixed text: `concat!(env!("PRODUCT"), "...")`, see build.rs.
pub const NAME: &str = env!("PRODUCT");
/// On the screen at power on, only ASCII. Empty: no splash.
pub const SPLASH: &str = or(option_env!("PUSH_HACK_SPLASH"), "Splash!");
// the font has only these letters, and more do not fit
const _: () = {
    let (text, mut i) = (SPLASH.as_bytes(), 0);
    assert!(text.len() <= 34, "SPLASH in brand.env is too long");
    while i < text.len() {
        assert!(
            matches!(text[i], b' '..=b'~'),
            "SPLASH in brand.env: only ASCII"
        );
        i += 1;
    }
};
pub const SLUG: &str = or(option_env!("PUSH_HACK_SLUG"), "dev");
/// Links on our pages.
pub const HOME_URL: &str = or(option_env!("PUSH_HACK_HOME_URL"), "");
pub const HELP_URL: &str = or(option_env!("PUSH_HACK_HELP_URL"), "");
/// List of releases. Empty: this build never asks for updates.
pub const UPDATE_URL: &str = or(option_env!("PUSH_HACK_UPDATE_URL"), "");
/// List of hacks, for the hack.json of Push Catalog.
pub const CATALOG_URL: &str = or(option_env!("PUSH_HACK_CATALOG_URL"), "");
/// Of our yabridge. Empty: this build has none.
pub const BRIDGE_URL: &str = or(option_env!("PUSH_HACK_BRIDGE_URL"), "");
/// Public keys that updates must be signed with, a space between. Of a bench build: its own.
pub const RELEASE_KEYS: &str = or(option_env!("PUSH_HACK_RELEASE_KEYS"), "");
