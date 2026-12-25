// Runs before the scripts of a plugin's page: gives it what WebView2 gives a page, over HTTP.
(() => {
  const DOCUMENT = $DOCUMENT, ORIGIN = $ORIGIN, OTHERS = $OTHERS;
  const ask = window.fetch.bind(window), listeners = new Set(), bytes = new TextEncoder();
  // The page thinks that it is at ORIGIN
  const here = address => {
    const u = String(address);
    if (u === ORIGIN || u.startsWith(ORIGIN + '/')) return u.slice(ORIGIN.length) || '/';
    const other = OTHERS.find(o => u.startsWith(o + '/'));
    return other ? '/__push/at/' + u.replace('://', '/') : u;
  };

  // In their order, and all that waits at once: a turned knob is many messages. true and false: the user's hand
  let waits = [], busy = false;
  async function post(...news) {
    waits.push(...news);
    if (busy) return;
    busy = true;
    while (waits.length) {
      let to = '/__push/said?' + DOCUMENT, body;
      if (typeof waits[0] === 'boolean') to = '/__push/hand?' + (waits.shift() ? 1 : 0);
      else {
        const end = waits.findIndex(w => typeof w === 'boolean');
        body = new Blob(waits.splice(0, end < 0 ? waits.length : end));
      }
      try { await ask(to, {method: 'POST', body}); } catch (e) { /* the window is gone */ }
    }
    busy = false;
  }
  function send(kind, id = 0, text = '') {
    const data = bytes.encode(text);
    post(bytes.encode(`${kind} ${id} ${data.length}\n`), data);
  }

  // Push Manager must know when a button or a key is down: only the user changes the Set in Live. In front of
  // the messages that come from it
  const down = new Set();
  let wheel = 0;
  const hand = (what, on) => {
    const was = down.size > 0;
    on ? down.add(what) : down.delete(what);
    if (down.size > 0 !== was) post(!was);
  };
  const listen = (type, f) => window.addEventListener(type, f, {capture: true, passive: true});
  listen('pointerdown', () => hand('pointer', true));
  for (const type of ['pointerup', 'pointercancel', 'dragend', 'drop']) listen(type, () => hand('pointer', false));
  listen('keydown', e => hand('key ' + e.code, true));
  listen('keyup', e => hand('key ' + e.code, false));
  listen('wheel', () => {
    hand('wheel', true);
    clearTimeout(wheel);
    wheel = setTimeout(() => hand('wheel', false), 300);
  });
  window.addEventListener('blur', () => { for (const what of [...down]) hand(what, false); });

  const webview = {
    postMessage(m) { typeof m === 'string' ? send('text', 0, m) : send('json', 0, JSON.stringify(m) ?? 'null'); },
    postMessageWithAdditionalObjects(m) { this.postMessage(m); },
    addEventListener(type, f) { if (type === 'message') listeners.add(f); },
    removeEventListener(type, f) { listeners.delete(f); },
    hostObjects: {sync: {}, options: {}},
  };
  window.chrome = window.chrome || {};
  Object.defineProperty(window.chrome, 'webview', {value: webview, configurable: true});

  window.fetch = (to, options) => ask(to instanceof Request ? new Request(here(to.url), to) : here(to), options);
  const open = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function (method, to, ...rest) { return open.call(this, method, here(to), ...rest); };
  // A browser has it only with https
  if (window.crypto && !crypto.randomUUID) {
    crypto.randomUUID = () => '10000000-1000-4000-8000-100000000000'.replace(/[018]/g,
      c => (+c ^ crypto.getRandomValues(new Uint8Array(1))[0] & 15 >> +c / 4).toString(16));
  }

  window.__pushRun = text => { try { (0, eval)(text); } catch (e) { console.error(e); } };
  const run = window.__pushRun;
  const events = new EventSource('/__push/events?' + DOCUMENT);
  events.onmessage = async e => {
    const m = JSON.parse(e.data);
    if (m.kind === 'go') location.href = m.path;
    else if (m.kind === 'run') {
      let value;
      if (m.id) { try { value = (0, eval)(m.text); } catch (x) { console.error(x); } }
      else run(m.text);
      if (m.id) { let text; try { text = JSON.stringify(value); } catch (x) { /* a circle */ } send('result', m.id, text ?? 'null'); }
    } else {
      const event = new MessageEvent('message', {data: m.data});
      Object.defineProperty(event, 'source', {value: webview});
      for (const f of [...listeners]) { try { f.handleEvent ? f.handleEvent(event) : f.call(webview, event); } catch (x) { console.error(x); } }
    }
  };
  document.addEventListener('DOMContentLoaded', () => send('ready'));
  window.addEventListener('load', () => send('loaded'));

  // Push closes a window that nobody uses. Our page cannot see what happens in here
  let told = 0;
  for (const type of ['pointerdown', 'pointermove', 'wheel', 'keydown']) {
    window.addEventListener(type, () => {
      const now = Date.now();
      if (now - told < 20000) return;
      told = now;
      parent.postMessage('push-view-used', '*');
    }, {capture: true, passive: true});
  }
})();
