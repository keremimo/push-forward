use super::super::disk::cut::with_free;
use super::super::job::tests::Bench;
use super::super::store::tests::shop::tree;
use super::super::tests::{Files, KIND, form};
use super::*;
use hyper::body::Frame;
use std::sync::Mutex;
use std::thread;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

type Piece = Result<Bytes, &'static str>;

/// A client that sends when the test says so.
struct Slow(UnboundedReceiver<Piece>);

impl HttpBody for Slow {
    type Data = Bytes;
    type Error = &'static str;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, &'static str>>> {
        let next = self.0.poll_recv(cx);
        next.map(|piece| Some(piece?.map(Frame::data)))
    }
}

fn slow() -> (UnboundedSender<Piece>, Body) {
    let (to, from) = unbounded_channel();
    (to, Body::new(Slow(from)))
}

fn run<T>(f: impl Future<Output = T>) -> T {
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    runtime.enable_all().build().unwrap().block_on(f)
}

fn coming(body: impl Into<Body>) -> Coming {
    Coming {
        body: body.into(),
        kind: KIND.into(),
        size: 0,
        limits: LIMITS,
        stop: Stop::default(),
        told: Box::new(|_| {}),
    }
}

/// Gives the names that came in. After an error nothing is left.
fn receives(sh: &Bench, coming: Coming) -> Result<Vec<String>, (u16, String)> {
    match run(receive(sh.store.clone().unwrap(), coming)) {
        Ok(folder) => {
            let names = tree(folder.join("files"));
            sh.drop_folder(&folder);
            sh.clean();
            Ok(names)
        }
        Err(e) => {
            sh.clean();
            Err((e.status.as_u16(), e.text))
        }
    }
}

fn one(path: &str) -> Vec<u8> {
    form(&[(b"", "ok.txt", b"x"), (path.as_bytes(), "f", b"x")])
}

#[test]
fn refuses_paths() {
    let sh = Bench::new();
    let long = |n: usize| {
        let mut path = "d".repeat(NAME) + "/";
        path = path.repeat(PARTS);
        path.truncate(n);
        path
    };
    for bad in [
        "../a",
        "a/../../b",
        "/etc/a",
        "a//b",
        "a/./b",
        "a/",
        ".",
        "..",
        "a\\b",
        "a\x01b",
        &("d/".repeat(32) + "f"),
        &"n".repeat(256),
        &"p".repeat(9000),
        // PATH is more than 32 names can have
        &long(8192),
        &(long(8191) + "xx"),
    ] {
        let (status, text) = receives(&sh, coming(one(bad))).unwrap_err();
        assert_eq!(status, 400, "{bad:?}");
        let want = "A file has a path that cannot be used";
        assert!(text.starts_with(want) && text.len() < 200, "{text}");
    }
    let body = form(&[(b"a\xffb", "f", b"x")]);
    assert_eq!(receives(&sh, coming(body)).unwrap_err().0, 400);
    assert!(receives(&sh, coming(one(&long(8191)))).is_ok()); // too long to read it here
    for fine in ["d/".repeat(31) + "f", "Ö ü/ä".into()] {
        let names = receives(&sh, coming(one(&fine))).unwrap();
        assert!(names.contains(&fine), "{fine}");
    }
}

#[test]
fn refuses_what_is_no_upload() {
    let sh = Bench::new();
    let twice = "The same path is in the upload twice: ";
    let files: [Files; 4] = [
        &[(b"a", "f", b"1"), (b"a", "f", b"2")],
        &[(b"a", "f", b"1"), (b"a/b", "f", b"2")],
        &[(b"a/b", "f", b"1"), (b"a", "f", b"2")],
        &[(b"d/a", "f", b"1"), (b"e", "f", b""), (b"d/a", "f", b"2")],
    ];
    for files in files {
        let e = receives(&sh, coming(form(files))).unwrap_err();
        assert!(e.0 == 400 && e.1.starts_with(twice), "{e:?}");
    }
    let e = receives(&sh, coming(form(&[]))).unwrap_err();
    assert_eq!(e, (400, "There are no files in this upload.".into()));
    let text = Coming {
        kind: b"text/plain".into(),
        ..coming("x")
    };
    let e = receives(&sh, text).unwrap_err();
    assert!(
        e.0 == 400 && e.1.starts_with("This is not an upload: "),
        "{e:?}"
    );
    let whole = one("a");
    let e = receives(&sh, coming(whole[..whole.len() - 4].to_vec())).unwrap_err();
    assert!(
        e.0 == 400 && e.1.starts_with("The upload was cut off: "),
        "{e:?}"
    );
}

#[test]
fn exact_limits() {
    let hour = Duration::from_secs(3600);
    assert_eq!((LIMITS.bytes, LIMITS.files), (u64::MAX, 20_000)); // the disk is the limit
    assert_eq!((LIMITS.silence, LIMITS.whole), (hour / 60, 6 * hour));
    let sh = Bench::new();
    let ten = |body| Coming {
        limits: Limits {
            bytes: 10,
            files: 3,
            ..LIMITS
        },
        ..coming(body)
    };
    let e = receives(
        &sh,
        ten(form(&[(b"", "a", b"12345"), (b"", "b", b"123456")])),
    );
    let big = "There is not enough free space for this upload: 0.0 GB at most now.";
    assert_eq!(e, Err((507, big.into())));
    let all: Files = &[
        (b"", "a", b"12345"),
        (b"", "b", b"12345"),
        (b"", "c", b""),
        (b"", "d", b""),
    ];
    let e = receives(&sh, ten(form(all)));
    assert_eq!(e, Err((413, "Too many files: 3 at most.".into())));
    let names = receives(&sh, ten(form(&all[..3]))).unwrap();
    assert_eq!(names, ["a", "b", "c"]);
}

/// With the real limit. All that is around so many files counts little.
#[test]
fn so_many_files() {
    let sh = Bench::new();
    let names: Vec<String> = (0..20_001).map(|n| format!("d{}/{n}", n / 500)).collect();
    let all: Vec<_> = names
        .iter()
        .map(|n| (n.as_bytes(), "f", &b"x"[..]))
        .collect();
    let e = receives(&sh, coming(form(&all)));
    assert_eq!(e, Err((413, "Too many files: 20000 at most.".into())));
    let there = receives(&sh, coming(form(&all[..20_000]))).unwrap();
    assert_eq!(there.len(), 20_000 + 40);
}

#[test]
fn silence_and_the_hour_end_it() {
    let sh = Bench::new();
    let short = |silence, whole, body| Coming {
        limits: Limits {
            silence: Duration::from_millis(silence),
            whole: Duration::from_millis(whole),
            ..LIMITS
        },
        ..coming(body)
    };
    let (to, body) = slow();
    to.send(Ok(one("a")[..60].to_vec().into())).unwrap();
    let start = Instant::now();
    let e = receives(&sh, short(200, 60_000, body)).unwrap_err();
    let want = "The upload was cut off: no data came for too long";
    assert_eq!(e, (400, want.into()));
    assert!(start.elapsed() < Duration::from_secs(2));
    // all is there at once, but too late
    let e = receives(&sh, short(200, 0, one("a").into())).unwrap_err();
    assert_eq!(e, (408, "The upload took too long.".into()));
    // it never stalls
    let (to, body) = slow();
    let sends = thread::spawn(move || {
        for b in one(&"a".repeat(200)) {
            if to.send(Ok(vec![b].into())).is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
    let e = receives(&sh, short(200, 300, body)).unwrap_err();
    assert_eq!(e, (408, "The upload took too long.".into()));
    sends.join().unwrap();
}

#[test]
fn a_stop_in_the_middle_and_a_client_that_leaves() {
    let sh = Bench::new();
    let whole = one("a");
    for n in [0, 1, 60, whole.len() - 1] {
        let (to, body) = slow();
        to.send(Ok(whole[..n].to_vec().into())).unwrap();
        let coming = coming(body);
        let (stop, at) = (coming.stop.clone(), Arc::new(Mutex::new(None)));
        let begins = at.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            *begins.lock().unwrap() = Some(Instant::now());
            stop.stop();
        });
        let e = receives(&sh, coming).unwrap_err();
        assert_eq!(e, (500, "The job was stopped.".into()));
        let began = at.lock().unwrap().unwrap();
        assert!(began.elapsed() < Duration::from_secs(1));
        drop(to);
        let (to, body) = slow();
        to.send(Ok(whole[..n].to_vec().into())).unwrap();
        to.send(Err("connection closed")).unwrap();
        let e = receives(&sh, self::coming(body)).unwrap_err();
        assert!(
            e.0 == 400 && e.1.starts_with("The upload was cut off: "),
            "{e:?}"
        );
    }
}

/// More uploads that wait for the network than `work` has places.
#[test]
fn holds_no_place_while_it_waits() {
    let sh = Bench::new();
    run(async {
        let mut all = Vec::new();
        for _ in 0..40 {
            let (to, body) = slow();
            to.send(Ok(one("a")[..60].to_vec().into())).unwrap();
            let store = sh.store.clone().unwrap();
            all.push((to, tokio::spawn(receive(store, coming(body)))));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        let start = Instant::now();
        work(|| Ok(())).await.unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
        for (to, upload) in all {
            assert!(!upload.is_finished());
            drop(to);
            assert!(upload.await.unwrap().is_err());
        }
    });
    sh.clean();
}

/// All places of `work` are taken when an upload breaks off: what came goes all the same.
#[test]
fn a_broken_one_goes_without_a_place() {
    let sh = Bench::new();
    run(async {
        let (to, body) = slow();
        to.send(Ok(one("a")[..60].to_vec().into())).unwrap();
        let store = sh.store.clone().unwrap();
        let upload = tokio::spawn(receive(store, coming(body)));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let (begun, mut begins) = unbounded_channel();
        let mut holds = Vec::new();
        for _ in 0..24 {
            let (free, wait) = std::sync::mpsc::channel::<()>();
            let begun = begun.clone();
            let hold = tokio::spawn(work(move || {
                begun.send(()).unwrap();
                let _ = wait.recv();
                Ok(())
            }));
            holds.push((free, hold));
        }
        for _ in 0..24 {
            begins.recv().await.unwrap();
        }
        drop(to);
        let done = tokio::time::timeout(Duration::from_secs(5), upload).await;
        assert!(done.expect("waits for a place").unwrap().is_err());
        sh.clean();
        for (free, hold) in holds {
            drop(free);
            hold.await.unwrap().unwrap();
        }
    });
}

/// All that is free may come, but for the 3 GB that stay.
#[test]
fn as_big_as_the_disk_has_room() {
    let sh = Bench::new();
    let store = sh.store.clone().unwrap();
    let begins = |free: u64, limits, size| {
        let begun = with_free(move || free, || Upload::new(store.clone(), limits, size));
        begun.map(|(folder, upload)| {
            sh.drop_folder(&folder);
            upload.most
        })
    };
    let gb = 1 << 30;
    // more than the 2 GB of before, and more than 32 bits
    assert_eq!(begins(103 * gb, LIMITS, 90 * gb).ok(), Some(100 * gb));
    assert_eq!(begins(103 * gb, LIMITS, 0).ok(), Some(100 * gb)); // the size is not known
    let small = Limits {
        bytes: 10,
        ..LIMITS
    };
    assert_eq!(begins(103 * gb, small, 0).ok(), Some(10));
    // it says so before anything comes
    let e = begins(8 * gb, LIMITS, 6 * gb).unwrap_err();
    let want = "There is not enough free space for this upload: 5.0 GB at most now.";
    assert_eq!((e.status.as_u16(), &e.text[..]), (507, want));
    sh.clean();
}

/// What was there stays, whatever the cut.
#[test]
fn full_disk() {
    let sh = Bench::new();
    let e = with_free(|| 1 << 30, || new_upload(&sh).err());
    let want = "Push cannot do this now: there is not enough free space, 3 GB are needed";
    assert!(e.unwrap().starts_with(want));
    sh.clean();
}
