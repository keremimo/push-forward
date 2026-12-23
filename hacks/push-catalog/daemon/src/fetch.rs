//! Downloads: https://, http:// and file://, with limits. Uses nothing else of this package.

use rustls::crypto::aws_lc_rs;
use serde_json::Value;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ureq::Agent;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

const ARCHIVE: u64 = 1 << 30;
/// For a whole archive. Push Manager waits as long.
const ALL: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 30 * 60 });
/// Without a byte, and to connect.
const QUIET: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });

/// Opens a plain file only: what is there can be anything.
pub type OpenFile = fn(&Path) -> io::Result<File>;

/// Holds 5 MB for TLS: make it for one action, then drop it.
pub struct Client {
    agent: Agent,
    https_only: bool,
    open_file: OpenFile,
    no_roots: Option<String>, // why there are no CA files
}

impl Client {
    /// registry: address of the catalog. If it is https://, all that follows must be too.
    /// name: User-Agent.
    pub fn new(registry: &str, name: &str, open_file: OpenFile) -> Client {
        // CA files of the system, or SSL_CERT_FILE. None: each https:// fails and says why
        let (roots, no_roots) = usable(rustls_native_certs::load_native_certs());
        Client {
            no_roots,
            ..Client::with(registry, name, open_file, roots)
        }
    }

    fn with(
        registry: &str,
        name: &str,
        open_file: OpenFile,
        roots: Vec<Certificate<'static>>,
    ) -> Client {
        let https_only = scheme(registry) == "https";
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::Specific(Arc::new(roots)))
            .unversioned_rustls_crypto_provider(Arc::new(aws_lc_rs::default_provider()));
        let config = Agent::config_builder()
            .https_only(https_only) // redirects too
            .tls_config(tls.build())
            .user_agent(name)
            .timeout_connect(Some(QUIET))
            .timeout_per_read(Some(QUIET))
            .timeout_per_write(Some(QUIET));
        Client {
            agent: config.build().new_agent(),
            https_only,
            open_file,
            no_roots: None,
        }
    }

    /// limit: for all of it. most: bytes. None: it came, but it is no JSON.
    pub fn json(&self, url: &str, limit: Duration, most: u64) -> Result<Option<Value>, String> {
        match self.json_or_cut(url, limit, most)? {
            (None, Some(why)) => Err(why),
            (json, _) => Ok(json),
        }
    }

    /// The same, but it must be as long as the server has promised.
    pub fn whole_json(
        &self,
        url: &str,
        limit: Duration,
        most: u64,
    ) -> Result<Option<Value>, String> {
        let (json, cut) = self.json_or_cut(url, limit, most)?;
        cut.map_or(Ok(json), Err)
    }

    fn json_or_cut(
        &self,
        url: &str,
        limit: Duration,
        most: u64,
    ) -> Result<(Option<Value>, Option<String>), String> {
        let (_, mut body) = self.start(url, limit, most)?;
        let mut text = Vec::new();
        body.read_to_end(&mut text).map_err(|e| e.to_string())?;
        Ok((serde_json::from_slice(&text).ok(), body.cut))
    }

    /// Length if the server says it, and the body. An error of the body is a whole text, as the
    /// one here.
    pub fn open(&self, url: &str) -> Result<(Option<u64>, Body), String> {
        self.start(url, ALL, ARCHIVE)
    }

    fn start(&self, url: &str, time: Duration, most: u64) -> Result<(Option<u64>, Body), String> {
        let failed = |why: &str| failed(url, why);
        let (length, from): (_, Box<dyn Read>) = match scheme(url).as_str() {
            "https" => self.ask(url, time).map_err(|e| failed(&self.reason(&e)))?,
            _ if self.https_only => return Err(failed("only https:// is allowed here")),
            "http" => self.ask(url, time).map_err(|e| failed(&self.reason(&e)))?,
            "file" => {
                let path = local(url).ok_or_else(|| failed("not an address of a file"))?;
                let file = (self.open_file)(&path).map_err(|e| failed(&e.to_string()))?;
                (file.metadata().ok().map(|m| m.len()), Box::new(file))
            }
            _ => return Err(failed("not an address for a download")),
        };
        if length.is_some_and(|l| l > most) {
            return Err(failed(&too_big(most)));
        }
        let url = url.into();
        let body = Body {
            from,
            url,
            most,
            left: most,
            cut: None,
        };
        Ok((length, body))
    }

    fn ask(&self, url: &str, time: Duration) -> Result<(Option<u64>, Box<dyn Read>), ureq::Error> {
        let (start, mut again) = (Instant::now(), 2);
        let answer = loop {
            let left = time.saturating_sub(start.elapsed());
            let request = self.agent.get(url).config().timeout_global(Some(left));
            match request.build().call() {
                // mostly a kept connection that the server closes in this moment. Can ask again after a
                // redirect or a part of the headers too: nothing changes there by a GET
                Err(ureq::Error::Io(e)) if again > 0 && closed(&e) => again -= 1,
                done => break done?,
            }
        };
        let body = answer.into_body();
        Ok((body.content_length(), Box::new(body.into_reader())))
    }

    fn reason(&self, e: &ureq::Error) -> String {
        match (e, &self.no_roots) {
            (ureq::Error::RequireHttpsOnly(to), _) => {
                format!("it leads to {to}, only https:// is allowed")
            }
            // the words for it differ, so also with an error that has another reason
            (ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::Io(_), Some(why)) => {
                format!("{e}, no CA files: {why}")
            }
            _ => e.to_string(),
        }
    }
}

pub struct Body {
    from: Box<dyn Read>,
    url: String,
    most: u64,
    left: u64,
    /// Closed before the promised length. That is an end like any other, some servers count wrong:
    /// is the content broken, this is why.
    pub cut: Option<String>,
}

impl Read for Body {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if self.cut.is_some() {
            return Ok(0);
        }
        let n = match self.from.read(to) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                self.cut = Some(failed(&self.url, &e.to_string()));
                0
            }
            Err(e) => return Err(io::Error::other(failed(&self.url, &e.to_string()))),
            Ok(n) => n,
        };
        let left = self.left.checked_sub(n as u64);
        self.left = left.ok_or_else(|| io::Error::other(failed(&self.url, &too_big(self.most))))?;
        Ok(n)
    }
}

fn closed(e: &io::Error) -> bool {
    use io::ErrorKind::{BrokenPipe, ConnectionReset, UnexpectedEof};
    matches!(e.kind(), BrokenPipe | ConnectionReset | UnexpectedEof)
}

fn too_big(most: u64) -> String {
    match most >> 20 {
        0 => format!("more than {} KiB", most >> 10),
        mib => format!("more than {mib} MiB"),
    }
}

fn failed(url: &str, why: &str) -> String {
    one_line(&format!("download failed: {url} ({why})"))
}

/// A text from outside must not make lines of its own.
pub fn one_line(text: &str) -> String {
    text.replace(|c: char| c.is_control(), " ")
}

/// The CA files, or why there is none.
fn usable(
    found: rustls_native_certs::CertificateResult,
) -> (Vec<Certificate<'static>>, Option<String>) {
    let roots = found.certs.iter();
    let roots: Vec<_> = roots.map(|c| Certificate::from_der(c).to_owned()).collect();
    let why = || match found.errors.first() {
        Some(e) => e.to_string(),
        None => "none found".into(),
    };
    let why = roots.is_empty().then(why);
    (roots, why)
}

fn scheme(url: &str) -> String {
    let scheme = url.split_once("://").map_or("", |(s, _)| s);
    scheme.to_ascii_lowercase()
}

/// file:///a%20b, file://localhost/a
fn local(url: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let path = url.get("file://".len()..)?;
    let path = path.strip_prefix("localhost").unwrap_or(path);
    if !path.starts_with('/') {
        return None;
    }
    let mut out = Vec::new();
    let mut rest = path.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        let hex = |i: usize| after.get(i).and_then(|b| (*b as char).to_digit(16));
        (out, rest) = match (b, hex(0), hex(1)) {
            (b'%', Some(a), Some(b)) => (push(out, (a * 16 + b) as u8), &after[2..]),
            _ => (push(out, b), after),
        };
    }
    Some(std::ffi::OsString::from_vec(out).into())
}

fn push(mut to: Vec<u8>, b: u8) -> Vec<u8> {
    to.push(b);
    to
}

#[cfg(test)]
pub mod tests;
