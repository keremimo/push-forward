use super::*;
use crate::lock::tests::Folder;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::Mutex;
use std::thread::{sleep, spawn};

/// A server on 127.0.0.1, until the tests end. Pages can come later.
#[derive(Clone)]
pub struct Site(Arc<Inner>);

struct Inner {
    base: String,
    pages: Mutex<HashMap<String, Page>>,
    asked: Mutex<Vec<String>>,
}

#[derive(Clone)]
struct Page {
    answer: Vec<u8>, // head too
    stays: bool,     // does not close after it
    slow: bool,      // then a byte each 300 ms
    drops: usize,    // so often no answer, only closed
    after: Duration, // that comes so late
}

impl Site {
    pub fn new() -> Site {
        Site::start("http", |stream| Box::new(stream))
    }

    fn tls(folder: &Path) -> Site {
        certificates(folder);
        let chain = CertificateDer::from_pem_file(folder.join("good.pem")).unwrap();
        let key = PrivateKeyDer::from_pem_file(folder.join("good.key")).unwrap();
        let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![chain], key)
            .unwrap();
        let config = Arc::new(config);
        Site::start("https", move |stream| {
            let tls = ServerConnection::new(config.clone()).unwrap();
            Box::new(StreamOwned::new(tls, stream))
        })
    }

    fn start(
        scheme: &str,
        wrap: impl Fn(std::net::TcpStream) -> Box<dyn ReadWrite> + Send + 'static,
    ) -> Site {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let host = if scheme == "https" {
            "localhost"
        } else {
            "127.0.0.1"
        };
        let site = Site(Arc::new(Inner {
            base: format!("{scheme}://{host}:{port}"),
            pages: Mutex::default(),
            asked: Mutex::default(),
        }));
        let own = site.clone();
        spawn(move || {
            for stream in listener.incoming().flatten() {
                let (site, plain) = (own.clone(), stream.try_clone().unwrap());
                let stream = wrap(stream);
                spawn(move || {
                    let mut plain = plain;
                    let _ = site.answer(stream);
                    // closing with something unread is a reset, and that can eat the answer
                    let _ = plain.shutdown(std::net::Shutdown::Write);
                    let _ = plain.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = io::copy(&mut plain, &mut io::sink());
                });
            }
        });
        site
    }

    /// One request, then closed. Err: client went away.
    fn answer(&self, stream: Box<dyn ReadWrite>) -> io::Result<()> {
        let mut stream = BufReader::new(stream);
        let (mut first, mut agent) = (String::new(), String::new());
        stream.read_line(&mut first)?;
        loop {
            let mut line = String::new();
            stream.read_line(&mut line)?;
            if line.trim().is_empty() {
                break;
            }
            if let Some(name) = line.to_lowercase().strip_prefix("user-agent:") {
                agent = name.trim().into();
            }
        }
        let path = first.split(' ').nth(1).unwrap_or_default().to_string();
        self.0.asked.lock().unwrap().push(format!("{path} {agent}"));
        let page = self.0.pages.lock().unwrap().get(&path).cloned();
        let page = page.unwrap_or_else(|| Page {
            answer: b"HTTP/1.1 404 No\r\nContent-Length: 0\r\n\r\n".into(),
            stays: false,
            slow: false,
            drops: 0,
            after: Duration::ZERO,
        });
        if page.drops > 0 {
            let mut pages = self.0.pages.lock().unwrap();
            pages.get_mut(&path).unwrap().drops -= 1;
            drop(pages);
            sleep(page.after);
            return Ok(());
        }
        stream.get_mut().write_all(&page.answer)?;
        stream.get_mut().flush()?;
        let start = Instant::now();
        while page.slow && start.elapsed() < Duration::from_secs(20) {
            stream.get_mut().write_all(b" ")?;
            stream.get_mut().flush()?;
            sleep(Duration::from_millis(300));
        }
        if page.stays {
            sleep(Duration::from_secs(20));
        }
        Ok(())
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.0.base)
    }

    pub fn put(&self, path: &str, body: &[u8]) {
        self.raw(
            path,
            &format!("200 OK\r\nContent-Length: {}", body.len()),
            body,
            false,
        );
    }

    /// head: status and headers.
    pub fn raw(&self, path: &str, head: &str, body: &[u8], stays: bool) {
        let answer = [format!("HTTP/1.1 {head}\r\n\r\n").as_bytes(), body].concat();
        self.page(path, answer, stays, false);
    }

    fn page(&self, path: &str, answer: Vec<u8>, stays: bool, slow: bool) {
        let page = Page {
            answer,
            stays,
            slow,
            drops: 0,
            after: Duration::ZERO,
        };
        self.0.pages.lock().unwrap().insert(path.into(), page);
    }

    /// Never quiet for long, and never at the end.
    pub fn slow(&self, path: &str) {
        let head = "HTTP/1.1 200 OK\r\nContent-Length: 999\r\n\r\n";
        self.page(path, head.into(), false, true);
    }

    pub fn moved(&self, path: &str, to: &str) {
        let head = format!("302 Found\r\nContent-Length: 0\r\nLocation: {to}");
        self.raw(path, &head, b"", false);
    }

    /// "path name" of each request since the last call.
    pub fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.asked.lock().unwrap())
    }
}

trait ReadWrite: Read + Write + Send {}
impl<T: Read + Write + Send> ReadWrite for T {}

/// ca.pem, and good.pem of it for localhost.
fn certificates(folder: &Path) {
    let run = |line: &str| {
        let mut openssl = Command::new("openssl");
        let out = openssl.args(line.split(' ')).current_dir(folder).output();
        assert!(out.unwrap().status.success(), "openssl {line}");
    };
    let key = "-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes";
    std::fs::write(
        folder.join("ext"),
        "basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost\n",
    )
    .unwrap();
    run(&format!(
        "req -x509 {key} -days 30 -subj /CN=ca -keyout ca.key -out ca.pem"
    ));
    run(&format!(
        "req {key} -subj /CN=localhost -keyout good.key -out good.csr"
    ));
    run(
        "x509 -req -in good.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 30 -extfile ext -out good.pem",
    );
}

fn client(registry: &str) -> Client {
    Client::with(
        registry,
        "push-catalog/1.2.3",
        crate::file::open,
        Vec::new(),
    )
}

fn body(c: &Client, url: &str) -> Result<Vec<u8>, String> {
    let mut all = Vec::new();
    let (_, mut from) = c.open(url)?;
    from.read_to_end(&mut all).map_err(|e| e.to_string())?;
    assert_eq!(from.read(&mut [0]).unwrap(), 0);
    from.cut.map_or(Ok(all), Err)
}

const LONG: Duration = Duration::from_secs(20);
const MOST: u64 = 4 << 20;

#[test]
fn json_and_what_is_none() {
    let site = Site::new();
    let c = client(&site.url("/"));
    site.put("/a", b" {\"b\": [1]} ");
    let got = c.json(&site.url("/a"), LONG, MOST).unwrap().unwrap();
    assert_eq!(got["b"][0], 1);
    for bad in ["", "broken", "{} x", "<html>"] {
        site.put("/a", bad.as_bytes());
        assert_eq!(c.json(&site.url("/a"), LONG, MOST), Ok(None), "{bad}");
    }
    let mut big = vec![b' '; MOST as usize - 2];
    big.extend(b"{}");
    site.put("/a", &big);
    assert!(c.json(&site.url("/a"), LONG, MOST).unwrap().is_some());
    big.insert(0, b' ');
    let why = c.json(&site.url("/a"), LONG, 2 << 10).unwrap_err();
    assert!(why.ends_with("(more than 2 KiB)"), "{why}");
    let too_big = format!("download failed: {} (more than 4 MiB)", site.url("/a"));
    site.put("/a", &big);
    assert_eq!(c.json(&site.url("/a"), LONG, MOST), Err(too_big.clone()));
    site.raw("/a", "200 OK", &big, false); // length not said
    assert_eq!(c.json(&site.url("/a"), LONG, MOST), Err(too_big));
}

#[test]
fn each_request_has_our_name_also_after_a_redirect() {
    let site = Site::new();
    site.moved("/a", "/b");
    site.put("/b", b"text");
    assert_eq!(
        body(&client(&site.url("/")), &site.url("/a")).unwrap(),
        b"text"
    );
    assert_eq!(
        site.asked(),
        ["/a push-catalog/1.2.3", "/b push-catalog/1.2.3"]
    );
}

/// A connection that is used again can be closed by the server in that moment.
#[test]
fn a_connection_that_ends_without_an_answer() {
    let site = Site::new();
    let c = client(&site.url("/"));
    site.put("/a", b"text");
    let drops = |n| site.0.pages.lock().unwrap().get_mut("/a").unwrap().drops = n;
    drops(2);
    assert_eq!(body(&c, &site.url("/a")).unwrap(), b"text");
    assert_eq!(site.asked().len(), 3);
    drops(9);
    let why = body(&c, &site.url("/a")).unwrap_err();
    assert!(why.contains("disconnected"), "{why}");
    assert_eq!(site.asked().len(), 3);
    // all tries together have the time of one
    let late = Duration::from_millis(800);
    site.0.pages.lock().unwrap().get_mut("/a").unwrap().after = late;
    let (start, limit) = (Instant::now(), Duration::from_secs(1));
    c.json(&site.url("/a"), limit, MOST).unwrap_err();
    let took = start.elapsed();
    assert!(took >= late && took < late * 2, "{took:?}");
    assert_eq!(site.asked().len(), 2);
}

#[test]
fn errors_are_one_line_with_the_address() {
    let site = Site::new();
    let c = client(&site.url("/"));
    site.moved("/circle", "/circle");
    site.moved("/file", "file:///etc/hosts");
    site.raw("/cut", "200 OK\r\nContent-Length: 9", b"half", false);
    site.raw("/403", "403 No\r\nContent-Length: 0", b"", false);
    for path in ["/circle", "/file", "/cut", "/403", "/none"] {
        let url = site.url(path);
        let why = body(&c, &url).unwrap_err();
        assert!(
            why.starts_with(&format!("download failed: {url} (")),
            "{why}"
        );
        assert!(!why.contains('\n') && why.ends_with(')'), "{why}");
        assert!(c.json(&url, LONG, MOST).is_err());
    }
    for bad in [
        "",
        "x",
        "ftp://127.0.0.1/a",
        "data:,a",
        "http://",
        "http://a b/",
        "file://host/a",
        "http://127.0.0.1:1/a\nb",
    ] {
        let why = body(&c, bad).unwrap_err();
        assert!(
            why.starts_with("download failed: ") && !why.contains('\n'),
            "{why}"
        );
    }
}

#[test]
fn a_server_that_says_nothing_more_is_given_up() {
    let site = Site::new();
    let c = client(&site.url("/"));
    site.raw("/a", "200 OK\r\nContent-Length: 9", b"half", true);
    let start = Instant::now();
    body(&c, &site.url("/a")).unwrap_err();
    assert!(
        start.elapsed() >= QUIET && start.elapsed() < ALL,
        "{:?}",
        start.elapsed()
    );
    let start = Instant::now();
    c.json(&site.url("/a"), QUIET / 4, MOST).unwrap_err();
    assert!(start.elapsed() < QUIET, "{:?}", start.elapsed());
}

#[test]
fn a_server_that_is_slow_for_ever_is_given_up() {
    let site = Site::new();
    site.slow("/a");
    let start = Instant::now();
    body(&client(&site.url("/")), &site.url("/a")).unwrap_err();
    let took = start.elapsed();
    assert!(took >= ALL && took < ALL * 2, "{took:?}");
}

/// Its queue is full: nobody says yes or no. (A Mac says no.)
#[cfg(target_os = "linux")]
#[test]
fn a_server_that_takes_no_call_is_given_up() {
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = runtime.enable_all().build().unwrap();
    let _in = runtime.enter();
    let full = tokio::net::TcpSocket::new_v4().unwrap();
    full.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let full = full.listen(1).unwrap();
    let at = full.local_addr().unwrap();
    let call = || std::net::TcpStream::connect_timeout(&at, QUIET / 4);
    let calls: Vec<_> = (0..200).map_while(|_| call().ok()).collect();
    assert!(calls.len() < 200, "the queue has no end");
    let url = format!("http://{at}/a");
    let start = Instant::now();
    let why = body(&client(&url), &url).unwrap_err();
    let took = start.elapsed();
    assert!(
        took >= QUIET / 2 && took < ALL - QUIET / 2,
        "{took:?} {why}"
    );
}

#[test]
fn an_archive_that_is_too_big_is_refused_at_once() {
    let site = Site::new();
    let c = client(&site.url("/"));
    site.raw(
        "/a",
        &format!("200 OK\r\nContent-Length: {}", ARCHIVE + 1),
        b"",
        false,
    );
    let why = c.open(&site.url("/a")).err().unwrap();
    assert!(why.ends_with("(more than 1024 MiB)"), "{why}");
}

#[test]
fn files() {
    let t = Folder::new();
    let file = t.0.join("a b%");
    std::fs::write(&file, "text").unwrap();
    let dir = t.0.to_str().unwrap();
    let c = client("file:///catalog.json");
    for url in [
        format!("file://{dir}/a%20b%25"),
        format!("file://localhost{dir}/a b%"),
        format!("FILE://{dir}/a%20b%"),
    ] {
        assert_eq!(body(&c, &url).unwrap(), b"text", "{url}");
    }
    assert_eq!(
        c.open(&format!("file://{dir}/a%20b%25")).unwrap().0,
        Some(4)
    );
    for url in [
        format!("file://{dir}"),
        format!("file://{dir}/gone"),
        "file:///dev/zero".into(),
    ] {
        assert!(
            body(&c, &url)
                .unwrap_err()
                .starts_with(&format!("download failed: {url} ("))
        );
    }
}

// W6
#[test]
fn a_catalog_on_https_leads_to_nothing_else() {
    let t = Folder::new();
    let (safe, plain) = (Site::tls(&t.0), Site::new());
    let file = t.0.join("a");
    std::fs::write(&file, "text").unwrap();
    let roots =
        || vec![Certificate::from_pem(&std::fs::read(t.0.join("ca.pem")).unwrap()).unwrap()];
    let with = |registry: &str, roots| Client::with(registry, "x", crate::file::open, roots);
    let file = format!("file://{}", file.display());
    plain.put("/a", b"text");
    safe.put("/a", b"text");
    safe.moved("/same", &safe.url("/a"));
    safe.moved("/plain", &plain.url("/a"));

    let c = with(&safe.url("/catalog.json"), roots());
    assert_eq!(body(&c, &safe.url("/a")).unwrap(), b"text");
    assert_eq!(body(&c, &safe.url("/same")).unwrap(), b"text");
    for bad in [
        &plain.url("/a"),
        &file,
        &safe.url("/plain"),
        "ftp://127.0.0.1/a",
    ] {
        let why = body(&c, bad).unwrap_err();
        assert!(why.contains("only https:// is allowed"), "{why}");
        assert!(
            c.json(bad, LONG, MOST)
                .unwrap_err()
                .contains("only https:// is allowed")
        );
    }
    assert!(plain.asked().is_empty());

    for registry in [plain.url("/catalog.json"), "file:///catalog.json".into()] {
        let c = with(&registry, roots());
        for good in [
            &plain.url("/a"),
            &file,
            &safe.url("/a"),
            &safe.url("/plain"),
        ] {
            assert_eq!(body(&c, good).unwrap(), b"text", "{registry} {good}");
        }
    }
    // the right CA, another name
    let other = safe.url("/a").replace("localhost", "127.0.0.1");
    safe.asked();
    let why = body(&c, &other).unwrap_err();
    assert!(why.contains("certificate"), "{why}");
    assert!(safe.asked().iter().all(|a| a == " "), "nothing was asked");
    // a CA that we do not know
    safe.asked();
    let why = body(&with(&safe.url("/"), Vec::new()), &safe.url("/a")).unwrap_err();
    assert!(why.contains("certificate"), "{why}");
    assert!(safe.asked().iter().all(|a| a == " "), "nothing was asked");
}

#[test]
fn no_ca_files_and_why() {
    let gone = Folder::new().0.join("gone.pem");
    let found = rustls_native_certs::load_certs_from_paths(Some(&gone), None);
    let (roots, why) = usable(found);
    assert!(roots.is_empty());
    let why = why.unwrap();
    assert!(why.contains("gone.pem"), "{why}");
    let t = Folder::new();
    let safe = Site::tls(&t.0);
    let mut c = client(&safe.url("/"));
    c.no_roots = Some(why.clone());
    let said = body(&c, &safe.url("/a")).unwrap_err();
    assert!(said.contains(&why.replace('\n', " ")), "{said}");
    let plain = Site::new(); // needs none
    let said = body(&c, &plain.url("/a")).unwrap_err();
    assert!(!said.contains("gone.pem"), "{said}");
    let found = rustls_native_certs::load_certs_from_paths(Some(&t.0.join("ca.pem")), None);
    let (roots, why) = usable(found);
    assert_eq!((roots.len(), why), (1, None));
}
