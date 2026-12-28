//! The talk with the PushHack Remote Script: which answer belongs to which question, what it tells us by itself, and
//! whether it still is there. No thread and no clock in here, so tests need not wait.

use crate::live::LiveMsg;
use serde_json::{Value, json};
use std::time::Duration;

/// No line for so long: we ask. Still none: it is gone, though the connection may stand. A Live that hangs, or a
/// script that was turned off, can leave it open.
const ASK: Duration = Duration::from_secs(3);
const GONE: Duration = Duration::from_secs(8);
/// No tick for so long: the screen was not ours.
const CLOSED: Duration = Duration::from_secs(1);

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

/// Live said no.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    /// See docs/pushhack-remote-script.md, "Error codes".
    pub code: String,
    /// Some errors say more, for example which names would have been right. Else Null.
    pub data: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    /// A new connection: it knows nothing of what we asked before. Look at [`Script::state`].
    Up,
    Lost,
    Answer {
        id: u64,
        data: Result<Value, Refused>,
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
    ticked: Duration,
    /// Questions of [`Script::topics`]: the add-on does not know their numbers.
    own: Vec<u64>,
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
            ticked: Duration::ZERO,
            own: vec![],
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
    ///
    /// Only while [`Script::state`] is `Ready`: else nobody may hear it, and no answer comes. After [`Heard::Lost`] the
    /// answers to all open questions are lost too.
    pub fn ask(&mut self, ns: &str, cmd: &str, more: Value) -> u64 {
        debug_assert!(more.is_object(), "arguments have names: {more}");
        let mut v = if more.is_object() { more } else { json!({}) };
        v["ns"] = ns.into();
        v["cmd"] = cmd.into();
        self.send(v)
    }

    /// Which topics Live shall send. Say it as often as you like: only a change goes out. The ones that go on come first,
    /// in this order. A topic that is not in the list stays as it is.
    ///
    /// Live refuses all of them if it does not know one. That is a mistake in the add-on: it is in the log.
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
            let id = self.send(json!({"cmd": cmd, "topics": names}));
            self.own.push(id);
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
        self.own.clear();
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
                    let data = if ok {
                        Ok(data)
                    } else {
                        Err(Refused {
                            code: v["error"].as_str().unwrap_or("failed").into(),
                            data,
                        })
                    };
                    if let Some(i) = self.own.iter().position(|&n| n == id) {
                        self.own.swap_remove(i);
                        if let Err(no) = data {
                            eprintln!("live: no topics: {}", no.code);
                        }
                        return Heard::Nothing;
                    }
                    Heard::Answer { id, data }
                } else {
                    Heard::Nothing
                }
            }
        }
    }

    /// The silence until now does not count. [`Script::tick`] sees by itself that the screen was not ours; this is
    /// for the exact moment.
    pub fn wake(&mut self, now: Duration) {
        (self.heard, self.asked) = (now, false);
    }

    /// Call it with each [`crate::News::Tick`]. True: Live is silent for 8 s though we asked, it counts as lost.
    ///
    /// Live answers nothing while it works on a command. One that takes longer than that (a big plugin) looks like a
    /// Live that hangs: do not just send it again.
    pub fn tick(&mut self, now: Duration) -> bool {
        if now > self.ticked + CLOSED {
            self.wake(now);
        }
        self.ticked = now;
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
