//! Numbers of our releases: MAJOR.MINOR.PATCH, maybe -PRERELEASE, maybe a "v" in front (a git tag).
//! Order as semver 2.0. What comes after "+" does not count.

use std::cmp::Ordering;
use std::fmt::{self, Display, Formatter};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<String>,
}

impl Version {
    pub fn parse(text: &str) -> Result<Version, String> {
        let bad = |why: String| format!("semver: {text:?}: {why}");
        let all = text.strip_prefix('v').unwrap_or(text);
        let all = all.split_once('+').map_or(all, |(all, _)| all);
        let (core, pre) = match all.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (all, None),
        };
        let core: Vec<_> = core.split('.').collect();
        let [a, b, c] = core[..] else {
            return Err(bad("want MAJOR.MINOR.PATCH".into()));
        };
        let number = |text| number(text).ok_or_else(|| bad(format!("bad number {text:?}")));
        let core = [number(a)?, number(b)?, number(c)?];
        let pre: Vec<String> = pre.map_or(Vec::new(), |p| p.split('.').map(Into::into).collect());
        for part in &pre {
            let good = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
            let digits = part.bytes().all(|b| b.is_ascii_digit());
            if part.is_empty() || !part.bytes().all(good) || digits && !plain(part) {
                return Err(bad(format!("bad pre-release part {part:?}")));
            }
        }
        Ok(Version { core, pre })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

/// Digits, without a zero in front.
fn plain(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit()) && (text.len() == 1 || !text.starts_with('0'))
}

fn number(text: &str) -> Option<u64> {
    plain(text).then(|| text.parse().ok())?
}

impl Display for Version {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let [a, b, c] = self.core;
        write!(f, "{a}.{b}.{c}")?;
        match self.pre.is_empty() {
            true => Ok(()),
            false => write!(f, "-{}", self.pre.join(".")),
        }
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Version) -> Ordering {
        let pre = || match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater, // release after its pre-releases
            (false, true) => Ordering::Less,
            _ => {
                let mut pairs = self.pre.iter().zip(&other.pre).map(|(a, b)| part(a, b));
                let first = pairs.find(|o| o.is_ne());
                first.unwrap_or_else(|| self.pre.len().cmp(&other.pre.len()))
            }
        };
        self.core.cmp(&other.core).then_with(pre)
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A number comes before a word.
fn part(a: &str, b: &str) -> Ordering {
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(a), Ok(b)) => a.cmp(&b),
        (Ok(_), _) => Ordering::Less,
        (_, Ok(_)) => Ordering::Greater,
        _ => a.cmp(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn the_order_is_that_of_go() {
        for (a, b) in [
            ("0.1.9-alpha", "0.1.10-alpha"),
            ("0.1.9", "0.1.10"),
            ("0.1.10", "0.2.0"),
            ("0.9.0", "1.0.0"),
            ("0.1.10-alpha", "0.1.10-beta"),
            ("0.1.10-beta", "0.1.10-rc.1"),
            ("0.1.10-rc.1", "0.1.10-rc.2"),
            ("0.1.10-rc.2", "0.1.10-rc.10"),
            ("0.1.10-rc.10", "0.1.10"),
            ("0.1.10-alpha", "0.1.10"),
            ("0.1.10-alpha", "0.1.10-alpha.1"),
            ("0.1.10-alpha.1", "0.1.10-alpha.beta"),
            ("0.1.9", "0.1.10-alpha"),
            ("v0.1.9-alpha", "v0.1.10-alpha"),
            ("0.1.9-alpha", "v0.1.10-alpha"),
        ] {
            assert!(v(a) < v(b) && v(b) > v(a), "{a} {b}");
            assert_eq!(v(a).cmp(&v(a)), Ordering::Equal);
        }
        assert_eq!(v("v0.1.10-alpha"), v("0.1.10-alpha+abc123"));
    }

    #[test]
    fn what_is_no_version_is_refused() {
        for bad in [
            "",
            "dev",
            "1",
            "1.2",
            "1.2.3.4",
            "a.b.c",
            "1.2.x",
            "-1.2.3",
            "1.2.3-",
            "1.2.3-alpha..1",
            "01.2.3",
            "1.2.3-01",
            "1.2.3 ",
            "v",
            "1.2.99999999999999999999",
        ] {
            assert!(Version::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(v("v0.1.10-alpha").to_string(), "0.1.10-alpha");
        assert!(v("v0.1.10-alpha").is_prerelease() && !v("1.0.0").is_prerelease());
    }
}
