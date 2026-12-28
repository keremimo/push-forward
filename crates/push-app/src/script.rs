//! The talk with the PushHack Remote Script: which answer belongs to which question, what it tells us by itself, and
//! whether it still is there. No thread and no clock in here, so tests need not wait.

use crate::live::LiveMsg;
use serde_json::{Value, json};
use std::time::Duration;

/// No line for so long: we ask. Still none: it is gone, though the connection may stand. A Live that hangs, or a
/// script that was turned off, can leave it open.
const ASK: Duration = Duration::from_secs(3);
const GONE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Away,
    /// Connected, but the user has to update PushForward and restart Live.
    Old,
    Ready,
}

/// Give it to [`crate::Out::live`] or [`crate::Out::hang_up`].
#[derive(Clone, Debug, PartialEq)]
pub enum ToLive {
    Line(Value),
    HangUp,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    /// A new connection: it knows nothing of what we asked before. Look at [`Script::state`].
    Up,
    Lost,
    Answer {
        id: u64,
        /// Or the code of the error.
        data: Result<Value, String>,
    },
    Topic {
        name: String,
        data: Value,
    },
    Nothing,
}

#[derive(Debug)]
pub struct Script {
    needs: [u32; 3],
    state: State,
    /// Of the last question. Never starts again: an old answer must not fit a new question.
    id: u64,
    /// What Live sends us by itself.
    on: Vec<&'static str>,
    /// The last line from Live, and if we asked for one since.
    heard: Duration,
    asked: bool,
    out: Vec<ToLive>,
}

impl Script {
    /// `needs`: the first script that can do what the add-on wants.
    pub fn new(needs: [u32; 3]) -> Self {
        Self {
            needs,
            state: State::Away,
            id: 0,
            on: vec![],
            heard: Duration::ZERO,
            asked: false,
            out: vec![],
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// What goes to Live now.
    pub fn take(&mut self) -> Vec<ToLive> {
        std::mem::take(&mut self.out)
    }

    fn send(&mut self, mut v: Value) -> u64 {
        self.id += 1;
        v["id"] = self.id.into();
        self.out.push(ToLive::Line(v));
        self.id
    }

    /// `more`: the arguments, an object. The number comes back with the answer.
    pub fn ask(&mut self, ns: &str, cmd: &str, more: Value) -> u64 {
        let mut v = json!({"ns": ns, "cmd": cmd});
        if let (Value::Object(v), Value::Object(more)) = (&mut v, more) {
            v.extend(more);
        }
        self.send(v)
    }

    /// Which topics Live shall send. Say it as often as you like: only a change goes out. The ones that go on come first,
    /// in this order.
    pub fn topics(&mut self, want: &[(&'static str, bool)]) {
        if self.state != State::Ready {
            return;
        }
        for (on, cmd) in [(true, "subscribe"), (false, "unsubscribe")] {
            let names: Vec<_> = want
                .iter()
                .filter(|w| w.1 == on && self.on.contains(&w.0) != on)
                .map(|w| w.0)
                .collect();
            if names.is_empty() {
                continue;
            }
            self.send(json!({"cmd": cmd, "topics": names}));
            if on {
                self.on.extend(names);
            } else {
                self.on.retain(|n| !names.contains(n));
            }
        }
    }

    fn lost(&mut self) {
        self.state = State::Away;
        self.on.clear();
        self.out.clear();
    }

    pub fn hear(&mut self, m: LiveMsg, now: Duration) -> Heard {
        self.wake(now);
        match m {
            LiveMsg::Up(version) => {
                self.lost();
                let n: Vec<u32> = version.split('.').map_while(|p| p.parse().ok()).collect();
                self.state = if n.len() == 3 && n[..] >= self.needs[..] {
                    State::Ready
                } else {
                    State::Old
                };
                Heard::Up
            }
            LiveMsg::Lost => {
                self.lost();
                Heard::Lost
            }
            LiveMsg::Line(mut v) => {
                let data = v.get_mut("data").map_or(Value::Null, Value::take);
                if let Some(name) = v["topic"].as_str() {
                    Heard::Topic {
                        name: name.into(),
                        data,
                    }
                } else if let Some(id) = v["id"].as_u64() {
                    let ok = v["ok"].as_bool() == Some(true);
                    Heard::Answer {
                        id,
                        data: if ok {
                            Ok(data)
                        } else {
                            Err(v["error"].as_str().unwrap_or("failed").into())
                        },
                    }
                } else {
                    Heard::Nothing
                }
            }
        }
    }

    /// Call it when the screen is ours again: the silence before that does not count.
    pub fn wake(&mut self, now: Duration) {
        (self.heard, self.asked) = (now, false);
    }

    /// Call it often while the screen is ours. True: Live is silent for too long, it counts as lost.
    pub fn tick(&mut self, now: Duration) -> bool {
        if self.state == State::Away {
            return false;
        }
        if now >= self.heard + GONE {
            self.lost();
            self.out.push(ToLive::HangUp);
            return true;
        }
        if now >= self.heard + ASK && !self.asked {
            self.asked = true;
            self.send(json!({"cmd": "hello"}));
        }
        false
    }
}

#[cfg(test)]
#[path = "script_tests.rs"]
mod tests;
