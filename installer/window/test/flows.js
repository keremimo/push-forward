// Pasted into demo.html by who tests it: goes through all flows, gives what is wrong. Not in the app
async function flows() {
  const wrong = [], wait = (ms) => new Promise((r) => setTimeout(r, ms));
  const text = () => document.body.innerText;
  const until = async (words) => { for (let i = 0; i < 80; i++) { if (text().includes(words)) return; await wait(50); } wrong.push(`never: ${words}`); };
  const press = (label) => { const b = [...document.querySelectorAll("button")].find((b) => b.textContent === label); b ? b.click() : wrong.push(`no button ${label}`); };
  const code = (value) => { document.querySelector(".code").value = value; press("Pair"); };
  window.slow = 120;
  state = pages.pair; find();
  await until("Type the code"); await wait(50);
  code("1"); await until("2 tries left"); code("123456");
  await until("Hold Shift and Select"); await until("not on your Push yet");
  press("Install"); await until("Live restarts"); press("Back"); await until("not on your Push yet"); press("Install"); press("Install now");
  await until("does not answer"); await until("Live asks on your Push"); await until("works on your Push");
  press("Done"); await until("All is well");
  press("Uninstall"); await until("Keep the data"); document.querySelector("[value=purge]").click(); press("Uninstall now");
  await until("is off your Push"); press("Remove this computer"); await until("no access any more");
  if (!called.some(([c, a]) => c === "start" && a.verb === "uninstall" && a.purge)) wrong.push("purge not asked");
  state = pages.update; find(); await until("AbletonOS was updated"); press("Repair"); press("Repair now"); await until("Repaired");
  state = pages.cut; find(); await until("The install stopped"); press("Save a report"); await until("push-hack-report.txt");
  state = pages.new; find(); await until("Did you just update"); press("No"); await until("Nothing was changed");
  state = pages.pair; tries = 1; find(); await until("Type the code"); await wait(50); code("9"); await until("Too many wrong codes");
  state = pages.nothing; find(); await until("No Push answers"); state = pages.same; await until("All is well");
  return wrong.length ? wrong : "all flows ok";
}
