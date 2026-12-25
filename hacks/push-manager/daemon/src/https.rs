//! GET over http:// and https://, with redirects, as Go does it. For updates. Blocks.

use axum::http::{HeaderMap, StatusCode};
use rustls::crypto::aws_lc_rs;
use std::io::{self, Read};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use ureq::Agent;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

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
