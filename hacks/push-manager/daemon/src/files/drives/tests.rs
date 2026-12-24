use super::*;
use std::future::Future;
use std::time::Duration;

fn names(all: &[&str]) -> Names {
    let mut names = Names::default();
    all.iter().for_each(|name| _ = names.add(name.into()));
    names
}

fn run<T>(f: impl Future<Output = T>) -> T {
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    runtime.enable_all().build().unwrap().block_on(f)
}

fn soon() -> Instant {
    Instant::now() + Duration::from_millis(300)
}

#[test]
fn each_drive_and_all_have_a_limit() {
    run(async {
        let drives = Drives::default();
        let claim = async |all: &[&str]| drives.claim(&names(all), soon()).await;
        assert!(claim(&[]).await.unwrap().is_none());
        let mut held = Vec::new();
        for name in ["a", "b", "c", "d"] {
            for _ in 0..EACH {
                held.push(claim(&[name]).await.unwrap().unwrap());
            }
            assert_eq!(claim(&[name]).await.err().unwrap().status, 503, "{name}");
        }
        assert_eq!(held.len(), ALL);
        assert!(claim(&["e"]).await.is_err());
        assert!(claim(&[]).await.is_ok()); // /data has nothing to do with it
        held.remove(0);
        drop(claim(&["e"]).await.unwrap());
        assert!(claim(&["b"]).await.is_err());
        drop(held);
        let state = drives.lock();
        assert!(state.busy.is_empty() && state.all == 0);
    });
}

#[test]
fn who_wants_two_waits_with_none() {
    run(async {
        let drives = Drives::default();
        let (a, both) = (names(&["a"]), names(&["b", "a"]));
        let mut held = Vec::new();
        for _ in 0..EACH {
            held.push(drives.claim(&a, soon()).await.unwrap());
        }
        let wait = |names: &Names| {
            let (drives, names) = (drives.clone(), names.clone());
            tokio::spawn(async move { drives.claim(&names, soon()).await })
        };
        let copies: Vec<_> = (0..10).map(|_| wait(&both)).collect();
        tokio::task::yield_now().await;
        for _ in 0..EACH {
            held.push(drives.claim(&names(&["b"]), soon()).await.unwrap());
        }
        drop(held);
        // the other way round too: none blocks another one
        let others: Vec<_> = (0..10).map(|_| wait(&names(&["a", "b"]))).collect();
        for copy in copies.into_iter().chain(others) {
            assert!(copy.await.unwrap().is_ok());
        }
    });
}

#[test]
fn a_client_that_goes_leaves_its_wait() {
    run(async {
        let drives = Drives::default();
        let a = names(&["a"]);
        let mut held = Vec::new();
        for _ in 0..EACH {
            held.push(drives.claim(&a, soon()).await.unwrap());
        }
        let wait = || {
            let (drives, a) = (drives.clone(), a.clone());
            tokio::spawn(async move { drives.claim(&a, soon()).await.map(|_| ()) })
        };
        let (gone, stays) = (wait(), wait());
        tokio::task::yield_now().await;
        assert_eq!(drives.lock().waits.len(), 2);
        gone.abort();
        let _ = gone.await;
        held.pop();
        assert!(stays.await.unwrap().is_ok());
        assert!(drives.lock().waits.is_empty());
    });
}

#[test]
fn work_learns_its_way_and_a_panic_gives_all_back() {
    run(async {
        let drives = Drives::default();
        let mut all = names(&["a"]);
        let mut times = 0;
        let found = find_on(&drives, &mut all, move || {
            times += 1;
            for name in ["a", "b", "c"] {
                enter(OsStr::new(name))?;
            }
            Ok((times, passed()))
        });
        assert_eq!(found.await.unwrap(), (3, names(&["a", "b", "c"])));
        assert_eq!(all, names(&["a", "b", "c"]));

        let broken = work_on(&drives, &all, || -> Result<(), _> { panic!("asked for") });
        assert_eq!(broken.await.unwrap_err().status, 500);
        assert_eq!(drives.lock().all, 0);
        // the next work on this thread may not go there
        let none = Names::default();
        let next = work_on(&drives, &none, || enter(OsStr::new("a")));
        assert_eq!(next.await.unwrap_err().status, 503);
    });
}
