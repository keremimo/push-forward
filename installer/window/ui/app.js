"use strict";
// One page at a time. What the Push does comes from the Push itself: we only show it.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

let name = "";
let host = "";
let found = null; // the last answer of `begin`
let turn = 0; // an answer for a page that is gone must not show a page

const STEPS = {
  check: "Check the files and your Push",
  save: "Keep a copy of what is there",
  files: "Copy the programs",
  services: "Start the programs",
  hacks: "Turn your add-ons on again",
  screen: "Add our screen and restart Live",
};
const AWAY = {
  check: "Check your Push",
  screen: "Take our screen out and restart Live",
  plugins: "Put your plugins back",
  services: "Stop our programs",
  files: "Delete our files",
};
const DOING = { install: "Installing", repair: "Repairing", uninstall: "Uninstalling" };

function make(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}
const say = (text, className = "") => make("p", { className }, text);
const button = (text, onclick, className = "") => make("button", { type: "button", className, onclick }, text);
const actions = (...all) => make("div", { className: "actions" }, ...all);

function display(now, where = "", tone = "") {
  if ($("now").textContent !== now) $("now").textContent = now;
  $("where").textContent = where;
  $("display").className = tone;
}
/** `at`: the pad that works. All before it are done. */
function pads(count = 8, at = -1, tone = "lit") {
  $("pads").replaceChildren(...Array.from({ length: count }, (_, i) =>
    make("li", { className: i < at ? "done" : i === at ? tone : "" })));
}
function page(title, ...nodes) {
  turn += 1;
  $("news").hidden = true;
  $("page").replaceChildren(make("h1", {}, title), ...nodes);
  ($("page").querySelector("input[type=text], .main") || $("page")).focus();
  return turn;
}

let news = null; // a newer app is out: its version, and ours
let calm = 0; // the turn of a page on which we may say so: nothing runs, and nobody waits
const getApp = (kind) => button("Get the newer app", () => invoke("show", { what: "app" }), kind);
function tell() {
  $("news").hidden = !news || calm !== turn;
}
/** Asks once at each launch. No answer, no internet: we say nothing. */
async function askForNews(updates) {
  if (!updates) return;
  const list = await (await fetch(updates)).json();
  news = await invoke("newest", { list });
  if (!news) return;
  $("news").replaceChildren(say(`Version ${news.version} is out. This app installs ${news.has}.`), getApp());
  tell();
}

/** Runs `f`, and shows its page only if the user is still here. */
async function call(command, args, then) {
  const mine = turn;
  try {
    const said = await invoke(command, args);
    if (mine === turn) await then(said);
  } catch (e) {
    if (mine === turn) trouble(String(e));
  }
}

function trouble(why) {
  display("That did not work", host, "bad");
  pads();
  page("What happened", say(why, "path"), actions(button("Try again", () => find(), "main"), more(["help"])));
}
function more(which) {
  const all = {
    help: ["Get help", () => invoke("show", { what: "help" })],
    report: ["Save a report", saveReport],
    uninstall: ["Uninstall", uninstall],
    repair: ["Repair", () => ready("repair")],
    signIn: ["Sign in to a plugin", signIn],
  };
  return make("div", { className: "more" }, ...which.map((w) => button(all[w][0], all[w][1], "plain")));
}

function welcome() {
  display(name, "for Ableton Push 3 Standalone");
  pads();
  page("Add-ons, plugins and new screens for your Push",
    say("You can take it off again at any time, with this same app."),
    actions(button("Go on", terms, "main")));
  calm = turn;
  tell();
}

/** Until the user has said yes here, the app does not look for a Push. Asked once: the yes is kept on this computer. */
function terms() {
  display("Read this first", "You use it at your own risk", "lit");
  pads();
  const yes = make("input", { type: "checkbox" });
  const go = button("Go on", () => { localStorage.setItem("agreed", "1"); find(); }, "main");
  go.disabled = true;
  yes.onchange = () => { go.disabled = !yes.checked; };
  page("Before you install",
    make("ul", { className: "terms" },
      make("li", {}, `${name} is not made, supported or approved by Ableton. Ableton, Live and Push are trademarks of Ableton AG.`),
      make("li", {}, "It changes how your Push works. Things can go wrong: a Push that needs a repair, lost Sets or files, or trouble in the middle of a show."),
      make("li", {}, `${name} comes as it is, with no warranty of any kind. The people who make it are not responsible for any damage or loss.`),
      make("li", {}, "You install and use it at your own risk. Back up your Sets, files and samples first.")),
    make("label", { className: "choice" }, yes, make("span", {}, "I have read this, and I accept it.")),
    actions(go, button("Back", welcome)));
  yes.focus(); // the button is off until then
}

function find(address) {
  if (address) host = address;
  display("Looking for your Push", host, "lit");
  pads(3, 0);
  page("Looking for your Push", say("Your Push must be on, and in the same network as this computer."));
  call("begin", { host }, arrived);
}

function arrived(said) {
  found = said;
  ({ nothing, new: another, pair, works: () => work(said.state), ready: () => home() })[said.stage]();
}

function nothing() {
  display("No Push found", host, "bad");
  pads();
  const field = make("input", { type: "text", placeholder: "192.168.1.20", spellcheck: false, autocomplete: "off" });
  const go = () => find(field.value.trim() || "push.local");
  field.onkeydown = (e) => { if (e.key === "Enter") go(); };
  const mine = page("No Push answers",
    say("Turn your Push on and wait until Live is there. Then check that your Push and this computer use the same Wi-Fi."),
    make("label", {}, "Still nothing? Type the IP address of your Push", field),
    say("You find it in the Settings of your Push.", "quiet"),
    ...(navigator.userAgent.includes("Mac") ? [say("On a Mac this app needs your permission: System Settings, Privacy & Security, Local Network.", "quiet")] : []),
    actions(button("Look again", go, "main"), more(["help"])));
  // The Push may still start, or the Mac waits for the permission: go on by itself
  const look = async () => {
    if (mine !== turn) return;
    const said = field.value ? null : await invoke("begin", { host }).catch(() => null);
    if (mine === turn && !field.value && said && said.stage !== "nothing") arrived(said);
    else setTimeout(look, 3000);
  };
  setTimeout(look, 3000);
}

function another() {
  display("Is this your Push?", host, "lit");
  pads();
  page("Did you just update AbletonOS?",
    say("Your Push shows another key than the last time. That is normal after an AbletonOS update or a reset."),
    say("If you did neither, choose No: it could be another device in your network."),
    actions(
      button("Yes, go on", () => call("trust", { seen: found.seen }, () => find()), "main"),
      button("No", () => { display("Stopped", host, "bad"); page("Nothing was changed", say("Check that your Push is the only one in your network, then look again."), actions(button("Look again", () => find()))); })));
}

function pair(note) {
  display("Your Push shows a code", host, "lit");
  pads(3, 1);
  const wrong = say(note || "", "wrong");
  wrong.setAttribute("role", "alert");
  const field = make("input", { type: "text", className: "code", inputMode: "numeric", maxLength: 8, autocomplete: "off", spellcheck: false });
  const go = button("Pair", send, "main");
  const mine = page("Type the code from your Push", make("label", {}, "Code", field), wrong, actions(go));
  field.onkeydown = (e) => { if (e.key === "Enter") send(); };
  go.disabled = true;
  invoke("ask_code").then(() => { go.disabled = false; }, (e) => { if (mine === turn) trouble(String(e)); });
  function send() {
    if (go.disabled || !field.value.trim()) return;
    go.disabled = true;
    call("answer", { code: field.value }, (said) => {
      if (said.right) return buttons();
      go.disabled = Boolean(said.locked);
      field.value = "";
      field.focus();
      wrong.textContent = said.locked ? "Too many wrong codes. Wait a few minutes, then open this app again."
        : said.left == null ? "That is not the code." : `Wrong code. ${said.left} ${said.left === 1 ? "try" : "tries"} left.`;
    });
  }
}

function buttons() {
  display("Press three buttons on your Push", host, "lit");
  pads(3, 2);
  page("Hold Shift and Select, then press Settings",
    make("div", { className: "keys" }, make("span", {}, "Shift"), "+", make("span", {}, "Select"), "+", make("span", {}, "Settings")),
    say("With this you allow this computer to change everything on your Push. Do it only on your own computer."));
  call("add_key", {}, (yes) => {
    if (yes) return find();
    display("Your Push did not allow it", host, "bad");
    page("The buttons were not pressed in time", actions(button("Try again", () => pair(), "main")));
  });
}

function home() {
  overview();
  calm = turn;
  // the Push is ahead: its page has the button
  if (found.newer >= 0) tell();
}
/** The Push has a newer version than this app. The app never puts its own over it. */
const behind = () => found.look.found === "ours" && found.newer < 0;
const olderApp = () => say(`This app has the older version ${found.has}. Your Push has version ${found.look.version}. Get the newer app first.`);

/** What is there, and only the buttons that fit. */
function overview() {
  const { look, has, newer } = found;
  const os = `AbletonOS ${look.os || "unknown"}`;
  const last = look.work;
  pads();
  if (last && last.done && !last.ok && last.error) return failed(last);
  const untested = look.os_known ? [] : [say(`${name} was not tested on AbletonOS ${look.os || "of this Push"}. Its screen stays off, and its web page works.`, "ask")];
  if (look.found === "none") {
    display("Push found", os);
    return page(`${name} is not on your Push yet`, say(`This installs version ${has}.`), ...untested,
      actions(button("Install", () => ready("install"), "main"), more(["report"])));
  }
  if (look.found === "original") {
    display("Push found", os);
    return page("The original Push Hack is on your Push", say(`${name} ${has} takes its place. Your add-ons and their data stay.`), ...untested,
      actions(button("Install over it", () => ready("install"), "main"), more(["report"])));
  }
  if (!look.start) {
    display("Repair needed", os, "lit");
    return page("AbletonOS was updated", say(`An update takes ${name} out. Your add-ons, plugins and presets are still there. Repair brings it back.`), ...(behind() ? [olderApp()] : []), ...untested,
      actions(behind() ? getApp("main") : button("Repair", () => ready("repair"), "main"), more(["uninstall", "report"])));
  }
  if (newer > 0) {
    display("Update ready", os);
    return page(`Version ${has} is ready`, say(`Your Push has version ${look.version}.`), ...untested,
      actions(button("Update", () => ready("install", "Update"), "main"), more(["signIn", "uninstall", "report"])));
  }
  display("All is well", os, "done");
  pads(8, 8);
  const older = newer < 0;
  page(`${name} ${look.version} is on your Push`,
    older ? say(`This app has the older version ${has}. With the newer one you can also repair.`) : say("There is nothing to do here."), ...untested,
    actions(button("Open its web page", () => invoke("show", { what: "push" }), "main"), ...(older ? [getApp()] : []), more(["signIn", ...(older ? [] : ["repair"]), "uninstall", "report"])));
}

function ready(verb, word = { install: "Install", repair: "Repair" }[verb]) {
  if (behind()) return page("A newer app is needed", olderApp(), actions(getApp("main"), button("Back", home)));
  page("Live restarts on your Push", say("Save your Set first. If there are changes, Live asks about them on your Push."),
    say("You can close this app while it works. Your Push goes on alone.", "quiet"),
    actions(button(`${word} now`, () => begin(verb, false), "main"), button("Back", home)));
}

// A plugin on the Push signs in with the browser of this computer. While this page is open, the answer of the
// maker's page finds its way to the Push.
let signs = 0; // the turn of its page, 0: another page
let signed = null; // the last state
function signIn() {
  signed = null;
  signPage({ stage: "none" });
  const mine = signs;
  invoke("sign_ins").then(() => {}, (e) => { if (signs === mine) trouble(String(e)); });
}
function signLeave() {
  signs = 0;
  invoke("stop_sign_ins");
  find();
}
function signPage(now, before) {
  const { stage, plugin, port } = now;
  const back = button(stage === "none" && before ? "Done" : "Back", signLeave);
  const web = button("Open its web page", () => invoke("show", { what: "push" }), stage === "none" && !before ? "main" : "");
  pads(3, { none: before ? 3 : 0, open: 1, taken: 1 }[stage], stage === "taken" ? "bad" : "lit");
  if (stage === "open") {
    display(`${plugin} waits for you`, host, "lit");
    signs = page("Now sign in", say("Press Open page in the window of the plugin, on this computer. Sign in there."),
      say("Leave this app open until the plugin has its answer."), actions(back));
  } else if (stage === "taken") {
    display("This app cannot help now", host, "bad");
    signs = page(`Another program here uses port ${port}`, say(`${plugin} needs this port too. You can still sign in:`),
      say("1. Press Open page in the window of the plugin, and sign in there."),
      say("2. At the end the browser shows an error, or a page of the other program. Copy the whole address of that page."),
      say("3. Paste it in the window of the plugin, under Open page."), actions(back));
  } else if (before) {
    display("The plugin has stopped waiting", host, "done");
    signs = page("Look at the window of the plugin", say("It shows if the sign-in worked. If not, start it again there: this app still waits."), actions(web, back));
  } else {
    display("Waiting for a plugin", host, "lit");
    signs = page("Sign in to a plugin", say("Some plugins sign in with a page in your browser. This app brings the answer to your Push."),
      say("1. Open the window of the plugin on the web page of your Push."), say("2. Start the sign-in there. Then come back to this page."),
      say("It works only while this page is open.", "quiet"), actions(web, back));
  }
}
listen("sign-in", ({ payload }) => {
  if (!signs || signs !== turn) return;
  if (payload.stage === "none" && (!signed || signed.stage === "none")) return;
  signPage(payload, signed);
  signed = payload;
});

function uninstall() {
  const choice = (value, title, text) => make("label", { className: "choice" },
    make("input", { type: "radio", name: "data", value, checked: value === "keep" }), make("span", {}, make("b", {}, title), make("br"), text));
  page(`Take ${name} off your Push`,
    choice("keep", "Keep my data", "Settings of your add-ons and your Windows plugins are back if you install once more."),
    choice("purge", "Delete everything", "Also the settings of your add-ons and the Windows plugins that you added. This cannot be undone."),
    say("Your Sets, presets and other plugins stay in both cases. Live restarts: save your Set first.", "quiet"),
    actions(button("Uninstall now", () => begin("uninstall", document.querySelector("[value=purge]").checked), "main"), button("Back", home)));
}

function begin(verb, purge) {
  const first = { verb, step: "check", steps: verb === "uninstall" ? Object.keys(AWAY) : Object.keys(STEPS).filter((s) => s !== "hacks" || verb === "repair") };
  progress(first, true);
  call("start", { verb, purge }, () => follow());
}
function work(state) {
  progress(state, true);
  follow();
}
function follow() {
  call("watch", {}, (end) => {
    if (end && end.ok) done(end);
    else if (end && end.error) failed(end);
    else find();
  });
}

let shown = null; // the state on the page, null: another page
function progress(state, fresh) {
  const words = state.verb === "uninstall" ? AWAY : STEPS;
  const at = state.steps.indexOf(state.step);
  display(DOING[state.verb], words[state.step], "lit");
  pads(state.steps.length, at);
  const list = make("ol", { className: "steps" }, ...state.steps.map((step, i) =>
    make("li", { className: i < at ? "done" : i === at ? "lit" : "" }, words[step])));
  const ask = state.asks ? [say("Live asks on your Push if it should save your Set. Answer there. Cancel stops it, and nothing is lost.", "ask")] : [];
  if (fresh) page(DOING[state.verb], list, ...ask);
  else $("page").replaceChildren(make("h1", {}, DOING[state.verb]), list, ...ask);
  shown = { state, turn };
}
listen("work", ({ payload }) => {
  if (!shown || shown.turn !== turn) return;
  if (payload && !payload.done && payload.steps) progress(payload, false);
  if (!payload) display("Your Push does not answer", "It works on alone. This app looks for it.", "lit");
});

function done(end) {
  pads(end.steps.length, end.steps.length);
  const notes = (end.notes || []).map((note) => say(note, "ask"));
  if (end.verb === "uninstall") {
    display("Uninstalled", host, "done");
    return page(`${name} is off your Push`, ...notes, say("This computer can still reach your Push. Take that away too if you do not need this app again."),
      actions(button("Remove this computer", () => call("forget", {}, () => {
        display("Removed", host, "done");
        page("This computer has no access any more", say("You can delete this app now."));
      }), "main"), button("Leave it", () => find())));
  }
  display(end.verb === "repair" ? "Repaired" : "Installed", `Version ${end.version}`, "done");
  page(`${name} works on your Push`, ...notes, say("Add-ons, plugins and settings are on its web page. Every computer and phone in your network can open it."),
    actions(button("Open its web page", () => invoke("show", { what: "push" }), "main"), button("Done", () => find())));
}

function failed(end) {
  const at = (end.steps || []).indexOf(end.step);
  display("Not finished", host, "bad");
  if (at >= 0) pads(end.steps.length, at, "bad");
  page({ install: "The install stopped", repair: "The repair stopped", uninstall: "The uninstall stopped" }[end.verb] || "It stopped", say(end.error, "path"),
    ...(end.notes || []).map((note) => say(note)),
    actions(button("Try again", () => (end.verb === "uninstall" ? uninstall() : ready(end.verb)), "main"),
      more([...(end.verb === "uninstall" ? [] : ["uninstall"]), "report", "help"])));
}

function saveReport() {
  const back = $("page").querySelector(".more");
  if (back) back.replaceChildren(say("Saving…", "quiet"));
  call("report", {}, (path) => page("The report is saved", say(path, "path"),
    say("It was not sent to anybody. It has versions and logs, and no names of your Sets or Wi-Fi."),
    actions(button("Show the folder", () => invoke("show", { what: "downloads" }), "main"), button("Back", () => find()))));
}

/** The first page of each launch. */
function start() {
  if (localStorage.getItem("agreed")) find();
  else welcome();
}

invoke("brand").then((said) => {
  ({ name, host } = said);
  document.title = `${name} Installer`;
  start();
  askForNews(said.updates).catch(() => {});
});
