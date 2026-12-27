//! GET over http:// and https://, with redirects, as Go does it. For updates, and downloads of plugins.
//! Blocks.

use crate::run::{On, Stop, readable};
use axum::http::header::CONTENT_LENGTH;
use axum::http::{HeaderMap, StatusCode};
use rustls::crypto::aws_lc_rs;
use std::io::{self, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;
use ureq::Agent;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

/// To connect, and to hear the first word.
const CONNECT: Duration = Duration::from_secs(30);
/// Of a download without a byte.
const STALL: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });
const STALLED: &str = "no data came for too long";
/// Then the status. `advice` knows it by this.
const ANSWERED: &str = "the server answered ";

/// For the end of a message about a download that failed with `why`, a text of `download` or of
/// `plugins::fetch`: a sentence with a space before it, or nothing. A server that answered shows that the
/// Push is on the internet, so the question about it comes only when none did.
pub fn advice(why: &str) -> &'static str {
    let gone = |status: &str| status.starts_with("404") || status.starts_with("410");
    match why.strip_prefix(ANSWERED) {
        Some(status) if gone(status) => {
            " The file is not at its address. That is not a problem of your Push."
        }
        Some(_) => " Try again later.",
        // the file changed, is not the one we tested, or its address is not https
        None if why.starts_with("the file ") || why.starts_with("the address ") => "",
        None => " Is the Push on the internet?",
    }
}

/// Made at the first use: the list of certificates is long.
pub struct Client {
    name: String,
    agent: OnceLock<(Agent, Option<String>)>,
}

pub struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Box<dyn Read>,
}

impl Client {
    /// `name`: for the User-Agent.
    pub fn new(name: String) -> Client {
        Client {
            name,
            agent: OnceLock::new(),
        }
    }

    /// `limit`: for all of it, with the body. A status like 404 is an answer, no error.
    pub fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        limit: Duration,
    ) -> Result<Answer, String> {
        let (agent, no_roots) = self.agent.get_or_init(|| agent(&self.name));
        let mut request = agent.get(url);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.config().timeout_global(Some(limit)).build();
        let answer = request.call().map_err(|e| match no_roots {
            Some(why) => format!("{e}, no CA files: {why}"),
            None => e.to_string(),
        })?;
        let (head, body) = answer.into_parts();
        Ok(Answer {
            status: head.status,
            headers: head.headers,
            body: Box::new(body.into_reader()),
        })
    }

    /// All `size` bytes of a file, only over https. No limit in all: 200 MB on a slow line take long.
    /// Err: half a sentence.
    pub fn download(&self, url: &str, size: u64, to: &mut impl Write) -> Result<(), String> {
        if !url
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
        {
            return Err("the address is not https".into());
        }
        let (agent, no_roots) = self.agent.get_or_init(|| agent(&self.name));
        // hash is of the file as it is
        let request = agent
            .get(url)
            .header("Accept-Encoding", "identity")
            .config();
        let request = request
            .https_only(true)
            .max_redirects(5)
            .timeout_connect(Some(CONNECT))
            .timeout_recv_response(Some(CONNECT))
            .timeout_per_read(Some(STALL))
            .build();
        let answer = request.call().map_err(|e| match (e, no_roots) {
            (ureq::Error::RequireHttpsOnly(_), _) => "the address is not https".into(),
            (e, Some(why)) => format!("{e}, no CA files: {why}"),
            (e, None) => e.to_string(),
        })?;
        if answer.status() != StatusCode::OK {
            return Err(format!("{ANSWERED}{}", answer.status()));
        }
        let length = answer.headers().get(CONTENT_LENGTH);
        let length = length.and_then(|n| n.to_str().ok()?.parse::<u64>().ok());
        if let Some(n) = length.filter(|n| *n != size) {
            return Err(format!("the file changed: it has {n} bytes, not {size}"));
        }
        let mut from = answer.into_body().into_reader().take(size);
        match io::copy(&mut from, to) {
            Ok(n) if n == size => Ok(()),
            Ok(n) => Err(format!("the download ended early, at {n} of {size} bytes")),
            Err(e) if e.kind() == ErrorKind::TimedOut => Err(STALLED.into()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// The body of a download, as it comes. No limit in all, 60 s without a byte. Its end (0 bytes) comes
/// only when all went well. Else an error: half a sentence. A thread of its own gets it, so that `stop`
/// ends also a read that waits.
pub struct Download {
    ours: UnixStream,
    /// The longest time without a byte.
    quiet: Duration,
    began: bool,
    whole: bool,
    /// After the last byte: went all well?
    word: Receiver<Result<(), String>>,
    stopped: Arc<AtomicBool>,
    _on: On,
}

impl Download {
    pub fn begin(
        get: impl FnOnce(&mut UnixStream) -> Result<(), String> + Send + 'static,
        stop: &Stop,
    ) -> io::Result<Download> {
        let (ours, mut theirs) = UnixStream::pair()?;
        let (tell, word) = channel();
        thread::Builder::new()
            .name("download".into())
            .spawn(move || {
                let _ = tell.send(get(&mut theirs)); // first: the end of `theirs` is seen at once
            })?;
        let (also_ours, stopped) = (ours.try_clone()?, Arc::new(AtomicBool::new(false)));
        let was = stopped.clone();
        let on = stop.on(move || {
            was.store(true, Ordering::SeqCst);
            let _ = also_ours.shutdown(Shutdown::Both);
        });
        Ok(Download {
            ours,
            quiet: CONNECT * 3 + STALL / 6, // connect, certificate, answer
            began: false,
            whole: false,
            word,
            stopped,
            _on: on,
        })
    }
}

impl Read for Download {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        // not a time limit of the socket: each signal would start that one again
        if !readable(&self.ours, self.quiet)? {
            return Err(io::Error::new(ErrorKind::TimedOut, STALLED));
        }
        let n = self.ours.read(into)?;
        if n > 0 && !self.began {
            self.began = true;
            self.quiet = STALL;
        }
        if n == 0 && !into.is_empty() && !self.whole {
            if self.stopped.load(Ordering::SeqCst) {
                return Err(io::Error::other("stopped"));
            }
            let word = self.word.recv_timeout(Duration::from_secs(5));
            let word = word.unwrap_or_else(|_| Err("Push Manager has a bug here".into()));
            word.map_err(io::Error::other)?;
            self.whole = true;
        }
        Ok(n)
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        let _ = self.ours.shutdown(Shutdown::Both); // `_on` can hold it open
    }
}

impl Answer {
    /// Err too: more than `most`.
    pub fn all(self, most: u64) -> io::Result<Vec<u8>> {
        let mut all = Vec::new();
        self.body.take(most + 1).read_to_end(&mut all)?;
        match all.len() as u64 > most {
            true => Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "answer is too big",
            )),
            false => Ok(all),
        }
    }
}

fn agent(name: &str) -> (Agent, Option<String>) {
    // CA files of the system, or SSL_CERT_FILE. None: each https:// fails and says why
    let found = rustls_native_certs::load_native_certs();
    let roots = found.certs.iter();
    let roots: Vec<_> = roots.map(|c| Certificate::from_der(c).to_owned()).collect();
    let no_roots = roots.is_empty().then(|| match found.errors.first() {
        Some(e) => e.to_string(),
        None => "none found".into(),
    });
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::Specific(Arc::new(roots)))
        .unversioned_rustls_crypto_provider(Arc::new(aws_lc_rs::default_provider()));
    let config = Agent::config_builder()
        .http_status_as_error(false)
        .tls_config(tls.build())
        .user_agent(name);
    (config.build().new_agent(), no_roots)
}
