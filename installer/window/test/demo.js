const want = location.search.slice(1) || "none";
const look = (more) => ({ stage: "ready", has: "1.0.0", newer: 1, look: { os: "3.23", os_known: true, found: "none", version: "", start: true, work: null, ...more } });
const pages = {
  welcome: look({}), none: look({}), original: look({ found: "original", version: "0.2.1" }), old: look({ found: "ours", version: "0.9.0" }),
  same: { ...look({ found: "ours", version: "1.0.0" }), newer: 0 }, newer: { ...look({ found: "ours", version: "1.1.0" }), newer: -1 },
  update: look({ found: "ours", version: "1.0.0", start: false, os: "3.24", os_known: false }),
  // AbletonOS was updated, and the Push has a newer version than the app
  behind: { ...look({ found: "ours", version: "1.1.0", start: false, os: "3.24", os_known: false }), newer: -1 },
  // the same, and what the newer app began there did not end well
  behindCut: { ...look({ found: "ours", version: "1.1.0", work: { verb: "repair", step: "services", steps: ["check", "save", "files", "services", "hacks", "screen"], done: true, ok: false, error: "It was stopped before it was done. Start it again: that is safe." } }), newer: -1 },
  nothing: { stage: "nothing" }, new: { stage: "new", seen: "k" }, pair: { stage: "pair" },
  cut: look({ work: { verb: "install", step: "services", steps: ["check", "save", "files", "services", "screen"], done: true, ok: false, error: "It was stopped before it was done. Start it again: that is safe." } }),
  looking: new Promise(() => {}),
};
if (want === "welcome") localStorage.removeItem("agreed"); else localStorage.setItem("agreed", "1");
let hear = () => {}, sign = () => {}, verb = "install", tries = 3, state = pages[want] || pages.none;
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
window.called = [];
window.__TAURI__ = {
  event: { listen: async (what, f) => { if (what === "sign-in") sign = f; else hear = f; } },
  core: { invoke: async (command, args = {}) => {
    window.called.push([command, args]);
    switch (command) {
      case "brand": return { name: "Demo", host: "push.local", updates: location.hash ? "data:application/json,[]" : "" };
      case "newest": return { version: "1.2.0", has: "1.0.0" };
      case "begin": await wait(50); return state;
      case "answer": if (args.code === "123456") return { right: true }; tries -= 1; return tries ? { left: tries } : { locked: true };
      case "add_key": await wait(window.slow || 1500); state = pages.none; return true;
      case "start": verb = args.verb; return null;
      case "sign_ins": return new Promise((_, no) => { window.signFails = no; }); // the test says what comes
      case "report": return "/Users/you/Downloads/push-hack-report.txt";
      case "watch": {
        const steps = verb === "uninstall" ? ["check", "screen", "plugins", "services", "files"] : ["check", "save", "files", "services", "screen"];
        for (const step of steps) { hear({ payload: { verb, steps, step, asks: step === "screen", done: false } }); await wait(window.slow || 500); if (step === "files" && verb === "install") { hear({ payload: null }); await wait(300); } }
        state = pages.same;
        return { verb, steps, step: steps.at(-1), version: "1.0.0", done: true, ok: true, notes: [] };
      }
    }
    return null;
  } },
};
