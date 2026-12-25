//! Pairing, as push.local/pair and push.local/ssh do it. Read from these pages on AbletonOS 3.23.

use crate::Error;
use std::time::Duration;
use ureq::Agent;
use ureq::http::{Response, StatusCode, header};

/// The user has to find three buttons on the Push.
const BUTTONS: Duration = Duration::from_secs(180);
const QUICK: Duration = Duration::from_secs(10);

/// What the Push says to a code.
#[derive(Debug, PartialEq)]
pub enum Code {
    Right,
    /// So many tries are left. None: the Push did not say it.
    Wrong(Option<u32>),
    /// The Push takes no more for now.
    Locked,
}

pub struct Pairing {
    agent: Agent,
    base: String,
    /// name=value. By hand: a flag of the Push's cookie must not make us lose it.
    cookies: Vec<(String, String)>,
}

impl Pairing {
    /// `host`: a name or an address, with a port if it is not 80.
    pub fn new(host: &str) -> Pairing {
        let config = Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .proxy(None) // it is in the local network
            .timeout_connect(Some(QUICK));
        Pairing {
            agent: config.build().into(),
            base: format!("http://{host}/api/v1/"),
            cookies: Vec::new(),
        }
    }

    fn post(
        &mut self,
        what: &str,
        kind: &str,
        body: &[u8],
        limit: Duration,
    ) -> Result<Response<ureq::Body>, Error> {
        let mut request = self.agent.post(format!("{}{what}", self.base));
        if !kind.is_empty() {
            request = request.header(header::CONTENT_TYPE, kind);
        }
        if !self.cookies.is_empty() {
            let all: Vec<_> = self
                .cookies
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            request = request.header(header::COOKIE, all.join("; "));
        }
        let answer = request
            .config()
            .timeout_global(Some(limit))
            .build()
            .send(body);
        let answer = answer.map_err(|e| match e {
            ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => Error::NotFound,
            ureq::Error::Timeout(ureq::Timeout::Connect | ureq::Timeout::Resolve) => {
                Error::NotFound
            }
            ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                Error::NotFound
            }
            e => Error::Cut(e.to_string()),
        })?;
        for cookie in answer.headers().get_all(header::SET_COOKIE) {
            let pair = cookie
                .to_str()
                .unwrap_or_default()
                .split(';')
                .next()
                .unwrap_or_default();
            if let Some((name, value)) = pair.trim().split_once('=') {
                self.cookies.retain(|(old, _)| old != name);
                self.cookies.push((name.into(), value.into()));
            }
        }
        Ok(answer)
    }

    /// Is there a Push, and does it know this pairing? Changes nothing, shows nothing on it.
    pub fn allowed(&mut self) -> Result<bool, Error> {
        match self.post("access-allowed", "", b"", QUICK)?.status() {
            StatusCode::OK => Ok(true),
            StatusCode::UNAUTHORIZED => Ok(false),
            other => Err(Error::NotAPush(other.to_string())),
        }
    }

    /// The Push shows a code.
    pub fn ask(&mut self) -> Result<(), Error> {
        match self.post("challenge", "", b"", QUICK)?.status() {
            ok if ok.is_success() => Ok(()),
            other => Err(Error::NotAPush(other.to_string())),
        }
    }

    /// The code that the user typed.
    pub fn answer(&mut self, code: &str) -> Result<Code, Error> {
        // not even sent: it would cost a try
        let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        if code.is_empty() || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Ok(Code::Wrong(None));
        }
        let body = format!(r#"{{ "secret": "{code}" }}"#);
        let answer = self.post(
            "challenge-response",
            "text/plain;charset=UTF-8",
            body.as_bytes(),
            QUICK,
        )?;
        let left = answer
            .headers()
            .get("X-Retries-Left")
            .and_then(|left| left.to_str().ok()?.trim().parse().ok());
        Ok(match answer.status() {
            StatusCode::OK => Code::Right,
            StatusCode::UNAUTHORIZED => Code::Wrong(left),
            _ => Code::Locked,
        })
    }

    /// Waits until the user presses Shift + Select + Settings on the Push. false: nobody did, or the Push said no.
    pub fn add_key(&mut self, public: &str) -> Result<bool, Error> {
        const EDGE: &str = "----push-connect-7d9f2b";
        let body = format!(
            "--{EDGE}\r\nContent-Disposition: form-data; name=\"key\"\r\n\r\n{}\r\n--{EDGE}--\r\n",
            public.trim()
        );
        let kind = format!("multipart/form-data; boundary={EDGE}");
        match self
            .post("add-ssh-key", &kind, body.as_bytes(), BUTTONS)?
            .status()
        {
            StatusCode::OK => Ok(true),
            StatusCode::UNAUTHORIZED => Err(Error::NotPaired),
            _ => Ok(false),
        }
    }
}
