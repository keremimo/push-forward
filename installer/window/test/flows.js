// Pasted into demo.html by who tests it: goes through all flows, gives what is wrong. Not in the app
async function flows() {
  const wrong = [], wait = (ms) => new Promise((r) => setTimeout(r, ms));
  const text = () => document.body.innerText;
  const until = async (words) => { for (let i = 0; i < 80; i++) { if (text().includes(words)) return; await wait(50); } wrong.push(`never: ${words}`); };
  const press = (label) => { const b = [...document.querySelectorAll("button")].find((b) => b.textContent === label); b ? b.click() : wrong.push(`no button ${label}`); };
  const code = (value) => { document.querySelector(".code").value = value; press("Pair"); };
  window.slow = 120;
  // a new user: no look for a Push before the yes
  const before = called.length, begun = () => called.slice(before).some(([c]) => c === "begin");
  localStorage.removeItem("agreed");
  state = pages.none; start(); await until("take it off again"); press("Go on"); await until("Before you install");
  press("Back"); await until("take it off again"); press("Go on"); await until("at your own risk");
  press("Go on"); await wait(150);
  if (begun() || !text().includes("Before you install")) wrong.push("goes on without a yes");
  if (localStorage.getItem("agreed") !== null) wrong.push("a yes that nobody gave");
  document.querySelector("[type=checkbox]").click(); press("Go on"); await until("not on your Push yet");
  if (localStorage.getItem("agreed") !== "1" || !begun()) wrong.push("the yes is not kept");
  // the next launch does not ask again
  const asks = () => ["take it off again", "Before you install"].some((words) => text().includes(words));
  start(); await wait(20); if (asks()) wrong.push("asks at each launch"); await until("not on your Push yet");
  state = pages.pair; find();
  await until("Type the code"); await wait(50);
  code("1"); await until("2 tries left"); code("123456");
  await until("Hold Shift and Select"); await until("not on your Push yet");
  press("Install"); await until("Live restarts"); press("Back"); await until("not on your Push yet"); press("Install"); press("Install now");
  await until("does not answer"); await until("Live asks on your Push"); await until("works on your Push");
  press("Done"); await until("All is well");
  press("Uninstall"); await until("Keep my data"); document.querySelector("[value=purge]").click(); press("Uninstall now");
  await until("is off your Push"); press("Remove this computer"); await until("no access any more");
  if (!called.some(([c, a]) => c === "start" && a.verb === "uninstall" && a.purge)) wrong.push("purge not asked");
  state = pages.update; find(); await until("AbletonOS was updated"); press("Repair"); press("Repair now"); await until("Repaired");
  const signs = (stage) => sign({ payload: { stage, plugin: "Demo Synth", port: 8080 } });
  state = pages.same; find(); await until("All is well"); press("Sign in to a plugin"); await until("Waiting for a plugin");
  signs("none"); signs("open"); await until("Demo Synth waits for you"); signs("none"); await until("has stopped waiting");
  signs("taken"); await until("Another program here uses port 8080"); press("Back"); await until("All is well");
  if (!called.some(([c]) => c === "stop_sign_ins")) wrong.push("still listens");
  signs("open"); await wait(50); if (text().includes("waits for you")) wrong.push("a sign-in on another page");
  press("Sign in to a plugin"); await until("Waiting for a plugin"); window.signFails("Update it first."); await until("Update it first."); press("Try again"); await until("All is well");
  state = pages.cut; find(); await until("The install stopped"); press("Save a report"); await until("push-hack-report.txt");
  state = pages.new; find(); await until("Did you just update"); press("No"); await until("Nothing was changed");
  state = pages.pair; tries = 1; find(); await until("Type the code"); await wait(50); code("9"); await until("Too many wrong codes");
  state = pages.nothing; find(); await until("No Push answers"); state = pages.same; await until("All is well");
  // a newer app is out: only on pages where nothing runs, and one button for it
  const told = () => !document.getElementById("news").hidden, gets = () => [...document.querySelectorAll("button")].filter((b) => b.textContent === "Get the newer app" && b.offsetParent).length;
  if (told()) wrong.push("says a newer app without one");
  await askForNews("data:application/json,[]"); if (!told() || gets() !== 1) wrong.push("does not say that a newer app is out");
  press("Uninstall"); if (told()) wrong.push("says it on a page with a question"); press("Back"); if (!told()) wrong.push("does not say it again");
  state = pages.none; find(); if (told()) wrong.push("says it while it looks"); await until("not on your Push yet"); if (!told()) wrong.push("not before an install");
  press("Install"); press("Install now"); await wait(100); if (told()) wrong.push("says it while it installs"); await until("works on your Push"); press("Done"); await until("All is well");
  state = pages.newer; find(); await until("older version"); if (told() || gets() !== 1) wrong.push("two buttons for the newer app"); press("Get the newer app");
  if (!called.some(([c, a]) => c === "show" && a.what === "app")) wrong.push("the button does nothing");
  // an older app never puts its version over a newer one
  const has = (label) => [...document.querySelectorAll("button")].some((b) => b.textContent === label);
  state = pages.behind; find(); await until("AbletonOS was updated"); if (has("Repair")) wrong.push("an older app offers a repair");
  if (!text().includes("older version") || told() || gets() !== 1) wrong.push("no way to the newer app before a repair");
  if (!has("Uninstall")) wrong.push("no uninstall with an older app");
  state = pages.behindCut; find(); await until("The repair stopped"); press("Try again"); await wait(100);
  if (has("Repair now") || !text().includes("older version") || gets() !== 1) wrong.push("an older app tries a repair again");
  news = null; state = pages.same; find(); await until("All is well"); await askForNews("http://127.0.0.1:9/").catch(() => {}); if (told()) wrong.push("no internet, and it says something");
  return wrong.length ? wrong : "all flows ok";
}
