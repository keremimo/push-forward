# push-app

What every add-on in Rust needs: the session with Home, pictures, buttons and lights, and the line to Live.
Use it with `push-draw` (drawing), `push-midi` (MIDI) and `push-device` (instruments and effects in Live).

Start with [`examples/smallest.rs`](examples/smallest.rs). [`examples/follower.rs`](examples/follower.rs) has a thread of
its own and hears other add-ons. How to set up the repository is in
[docs/adding-a-hack.md](../../docs/adding-a-hack.md), "In Rust".

| Part | What it does |
|---|---|
| `run`, `App`, `News`, `Out` | The threads and the loop. Your `App` gets news and answers with pictures, lights and lines for Live |
| `Wake`, `App::start` | Your own threads reach the loop, see below |
| `script::Script` | Numbers your questions to Live, finds the answers, turns topics on and off, and sees when Live hangs. For an add-on that talks to Live |
| `web::{Request, Answer}`, `App::web` | The web page of your add-on, see below |
| `harmony` | Tells other add-ons what you play. `Follower` picks whom to follow and says what they play now ([docs/harmony-sync.md](../../docs/harmony-sync.md)). Names chords, finds the key |
| `store` | The settings file alone, for an add-on that cannot use `run` |
| `home`, `http`, `live` | The connections alone, for an add-on that cannot use `run` |

What `run` takes care of:

- Presses come only while the screen is yours. A picture or a light at any other time is dropped.
- If Push Manager is slow, it gets only the newest picture.
- Push Manager, Live and the Push itself may go away and come back at any time. Your `App` hears when the screen is
  gone (`Blur`), when Live is gone or back, and when the Push is back (`Push`).
- `Out::light` remembers what each light shows. Only what changed goes to the Push, so you can send all lights each time.
- `Out::card` sends the card only when it changed, at most twice a second. The last one always goes out.
- `Out::save` keeps one JSON value for the next start, in `/data/push-hack/data/<id>/settings.json`. After a power cut
  the file has the old value or the new one. A damaged file is renamed to `settings.json.bad`, and you start with
  `Null`. More than 1 MB is not written: the log says so.
- While the screen is not yours, the loop sleeps. There is no `Tick`.
- If Push Display is missing, or Push has started without it, no picture shows. The log says so within half a minute
  (`screen: ...`), with the reason of the start check, and again when it is back. If Push Manager does not answer, the log has `home: no session`.
- `/dev/snd` stays closed for the first 30 seconds after power on (USB-A, see `push-midi`). Your web page and Live work
  before that.

What you take care of:

- Never wait in `App::on`. All of your add-on runs in that one thread. For long work make a thread of your own (see
  below).
- After `Focus` and after `Push`, draw all and send all lights. `Focus` can come again while the screen is yours.
- `Out::save`: send what the user set, not what changes by itself. Read it with care, it can be from another version.
- With `Script`: pass on each `News::Live` (`hear`) and each `News::Tick` (`tick`), then send what `take` gives. Ask only
  while `state()` is `Ready`.
- Text on the screen is ASCII.

More that you can do with the screen:

| Call | What it does |
|---|---|
| `Out::leave(To::Live)`, `Out::leave(To::Home)` | Gives the screen away. `Blur` comes when it is gone |
| `Out::open()` | Asks for the screen, as if the user had chosen you in Home |
| `Out::input(false)` | You keep the screen, Live gets buttons, pads and lights. With `true` you get them back, and `Focus` comes |
| `Config::pads_to_live` | Live keeps the pads and the touch strip all the time. You hear them too |
| `Focus { device_view }` | You are open in place of Push's device view, because one of your Live devices is selected |
| `Pressure`, `Strip` | How hard a pad is held, and where a finger is on the touch strip |

## Threads of your own

A sequencer, a file that takes long to load, or MIDI from other programs needs its own thread. `App::start` gives you a
`Wake`:

```rust
fn start(&mut self, wake: Wake) {
    let tx = self.tx.clone();
    thread::spawn(move || {
        let sample = load(); // takes long
        let _ = tx.send(sample);
        wake.wake();
    });
}
```

- Put what you have into a channel or a mutex first. Then call `wake`. Your `App` gets `News::Woken`, also while the screen
  is not yours. There you can use all of `Out`: the card, the web pages, Live, the settings.
- Many calls can come as one `Woken`. So take all that is there.
- Do not call `wake` from the thread that makes sound (`Sound::process` of `push-device`): that thread must never wait. Let
  it write into atomic values, and look at them in `Tick`.

## A web page

Give `hack.json` a `web_ui` and a port. Then `App::web` gets each request to that port:

```rust
fn web(&mut self, ask: &Request, _now: Duration, out: &mut Out) -> Answer {
    match (ask.method.as_str(), ask.path.as_str()) {
        ("GET", "/") => Answer::page(include_str!("page.html")),
        ("GET", "/api/state") => Answer::json(&json!({ "grid": self.grid })),
        ("POST", "/api/grid") => {
            self.grid = ask.json()["grid"].as_u64().unwrap_or(4);
            out.page(&json!({ "grid": self.grid })); // to all open pages
            Answer::json(&json!({ "ok": true }))
        }
        _ => Answer::not_found(),
    }
}
```

- It runs in the same thread as `App::on`, so your data needs no lock. Answer fast: a page waits 10 seconds at most.
- `out.page` sends to each open page: `new EventSource("/events").onmessage = e => ...JSON.parse(e.data)`. A page that
  opens later has missed it, so let it ask for the state first, and again in `onopen`.
- A `GET` must change nothing. The other methods come only from your own page, and from programs that are no browser: the
  page of another site gets 403.
- Everyone in the network can open the page, as with Push Manager.
- Limits: 4 MB for a request, 20 seconds, 24 connections, 12 pages that listen. A request must say its length.
- Texts from a file or from Live are not HTML. Put them into the page with `textContent`.

Tests: `cargo test -p push-app`. They need no Push and no Live.
