// ── State ──────────────────────────────────────────────────────────────────
// Advanced mode: browse /data, read-only. Kept in the browser.
let ADV = localStorage.getItem('pm-advanced') === '1';
const advQ = (first) => ADV ? (first ? '?' : '&') + 'advanced=1' : '';
function setAdvanced(on) {
  ADV = !!on;
  localStorage.setItem('pm-advanced', ADV ? '1' : '0');
  loadRoots(false);
}
const S = { path: null, crumbs: [], pendingDelete: null, pendingDeleteIsDir: false, renameInfo: null };
const CLIP = { src: null, name: null };

function copyToClip(path, name) {
  CLIP.src = path; CLIP.name = name;
  $('pb-label').textContent = name;
  $('paste-bar').classList.add('visible');
  toast('Copied "'+name+'" — navigate to destination and tap Paste', 'info');
}
function clearClip() {
  CLIP.src = null; CLIP.name = null;
  $('paste-bar').classList.remove('visible');
}
async function doPaste() {
  if (!CLIP.src || !S.path) return;
  const src = CLIP.src, name = CLIP.name;
  const dst = S.path + '/' + name;
  clearClip();
  try {
    await api('POST', '/api/copy', JSON.stringify({src, dst}));
    toast('Copied "'+name+'" here', 'success');
    loadDir(S.path, false);
  } catch(e) { toast('Copy failed: '+e.message, 'error'); }
}
const SORT = { key: 'name', dir: 1 }; // key: name|date|size, dir: 1=asc -1=desc

// ── Util ───────────────────────────────────────────────────────────────────
const $ = id => document.getElementById(id);
function esc(s) {
  return String(s??'').replace(/&/g,'&amp;').replace(/</g,'&lt;')
    .replace(/>/g,'&gt;').replace(/"/g,'&quot;');
}
const enc = encodeURIComponent;

const AUDIO   = new Set(['.wav','.aif','.aiff','.flac','.mp3','.ogg','.m4a','.opus','.aac']);
const ABLETON = new Set(['.als','.alc','.adg','.adv','.agr','.ams','.asd']);

function extBadge(ext) {
  if (!ext) return '';
  const cls = AUDIO.has(ext)||ABLETON.has(ext) ? ' audio' : '';
  return `<span class="ext-badge${cls}">${esc(ext.slice(1))}</span>`;
}
function fmtSize(b) {
  if (!b) return '';
  if (b<1024) return b+' B';
  if (b<1048576) return (b/1024).toFixed(1)+' KB';
  if (b<1073741824) return (b/1048576).toFixed(1)+' MB';
  return (b/1073741824).toFixed(2)+' GB';
}
function fmtDate(iso) {
  if (!iso) return '';
  const d=new Date(iso), now=new Date(), diff=now-d;
  if (diff<60000) return 'just now';
  if (diff<3600000) return Math.floor(diff/60000)+'m ago';
  if (diff<172800000) return Math.floor(diff/3600000)+'h ago';
  if (d.getFullYear()===now.getFullYear())
    return d.toLocaleDateString(undefined,{month:'short',day:'numeric'});
  return d.toLocaleDateString(undefined,{year:'2-digit',month:'short',day:'numeric'});
}

// ── Icons ──────────────────────────────────────────────────────────────────
const BASE = '/api/assets/Browser/';
function entryIcon(entry) {
  if (entry.is_dir) {
    const n = entry.name.toLowerCase();
    if (n.endsWith(' project') || n.endsWith(' project files') || n.endsWith('.als project'))
      return BASE+'Sidebar_CurrentProject.png';
    return BASE+'Sidebar_Folder.png';
  }
  const ext = (entry.extension||'').toLowerCase();
  if (ext === '.als') return BASE+'Set.png';
  if (ext === '.asd') return BASE+'DefaultSet.png';
  if (AUDIO.has(ext)) return BASE+'Audio.png';
  return null;
}
function iconHTML(entry) {
  const src = entryIcon(entry);
  if (!src) return '<div class="entry-icon"></div>';
  return `<div class="entry-icon"><img src="${src}" loading="lazy" alt=""></div>`;
}

// ── Sort ───────────────────────────────────────────────────────────────────
function sortEntries(entries) {
  return [...entries].sort((a, b) => {
    if (SORT.key === 'date') {
      return SORT.dir * (new Date(a.mod_time) - new Date(b.mod_time));
    }
    if (SORT.key === 'size') {
      return SORT.dir * ((a.size||0) - (b.size||0));
    }
    if (SORT.key === 'type') {
      if (a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1;
      return SORT.dir * (a.extension||'').localeCompare(b.extension||'');
    }
    // name: dirs first, then alpha
    if (a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1;
    return SORT.dir * a.name.toLowerCase().localeCompare(b.name.toLowerCase());
  });
}
function updateSortBar() {
  document.querySelectorAll('.sort-btn').forEach(btn => {
    const k = btn.dataset.sort;
    const active = k === SORT.key;
    btn.classList.toggle('active', active);
    const arrow = btn.querySelector('.sort-dir');
    if (active) {
      if (!arrow) btn.innerHTML += ' <span class="sort-dir">'+(SORT.dir===1?'↑':'↓')+'</span>';
      else arrow.textContent = SORT.dir===1?'↑':'↓';
    } else if (arrow) arrow.remove();
  });
}

// ── API ────────────────────────────────────────────────────────────────────
async function api(method, url, body) {
  const opts = {method};
  if (body instanceof FormData) { opts.body = body; }
  else if (body !== undefined && body !== null) {
    opts.body = typeof body === 'string' ? body : JSON.stringify(body);
    opts.headers = {'Content-Type':'application/json'};
  }
  const res = await fetch(url, opts);
  if (!res.ok) throw new Error(await res.text().catch(()=>`HTTP ${res.status}`));
  const ct = res.headers.get('content-type')||'';
  return ct.includes('json') ? res.json() : res;
}

// ── Toast ──────────────────────────────────────────────────────────────────
function toast(msg, type='info') {
  const icons = {success:'✓', error:'✕', info:'·'};
  const el = document.createElement('div');
  el.className = `toast ${type}`;
  el.innerHTML = `<span class="t-icon">${icons[type]||'·'}</span><span class="t-msg">${esc(msg)}</span>`;
  $('toast-wrap').appendChild(el);
  setTimeout(()=>{ el.classList.add('t-out'); setTimeout(()=>el.remove(),180); }, 3200);
}

// ── Sheet ──────────────────────────────────────────────────────────────────
function openSheet(path, name, isDir) {
  S.pendingDelete = path;
  S.pendingDeleteIsDir = !!isDir;
  const body = $('sh-body');
  if (isDir) {
    body.innerHTML = `Permanently delete <span class="sh-name">${esc(name)}</span> and <strong>all its contents</strong>`;
  } else {
    body.innerHTML = `Permanently delete <span class="sh-name">${esc(name)}</span>`;
  }
  $('overlay').classList.add('open');
}
function closeSheet(e) {
  if (e && e.target !== $('overlay')) return;
  $('overlay').classList.remove('open');
  S.pendingDelete = null;
}
async function doDelete() {
  const path = S.pendingDelete;
  $('overlay').classList.remove('open');
  S.pendingDelete = null;
  if (!path) return;
  try {
    const qs = S.pendingDeleteIsDir ? '&recursive=true' : '';
    await api('DELETE', `/api/delete?path=${enc(path)}${qs}`);
    toast('Deleted', 'success');
    await loadDir(S.path);
  } catch(e) { toast('Delete failed: '+e.message, 'error'); }
}

// ── Rename sheet ───────────────────────────────────────────────────────────
function openRenameSheet(path, name) {
  S.renameInfo = { path };
  $('rename-input').value = name;
  $('rename-overlay').classList.add('open');
  setTimeout(() => { $('rename-input').focus(); $('rename-input').select(); }, 150);
}
function closeRenameSheet(e) {
  if (e && e.target !== $('rename-overlay')) return;
  $('rename-overlay').classList.remove('open');
  S.renameInfo = null;
}
async function doRename() {
  const info = S.renameInfo;
  $('rename-overlay').classList.remove('open');
  S.renameInfo = null;
  if (!info) return;
  const newName = $('rename-input').value.trim();
  if (!newName || newName.includes('/')) { toast('Invalid name', 'error'); return; }
  const dir = info.path.substring(0, info.path.lastIndexOf('/'));
  const newPath = dir + '/' + newName;
  try {
    await api('POST', '/api/rename', JSON.stringify({old: info.path, new: newPath}));
    toast('Renamed to "'+newName+'"', 'success');
    await loadDir(S.path, false);
  } catch(e) { toast('Rename failed: '+e.message, 'error'); }
}

// ── Stats ──────────────────────────────────────────────────────────────────
let _statsTimer = null;

function showStats() {
  history.pushState({view:'stats'}, '');
  show('stats');
  $('btn-back').className = 'visible';
  $('header-sep').style.display = 'none';
  $('header-nav').style.display = 'none';
}
// ── Support report ──────────────────────────────
// One at a time on the Push, gone after an hour. `r.id` empty: none.
function showReport(r) {
  const has = !!(r && r.id);
  const get = $('report-get');
  get.style.display = has ? '' : 'none';
  $('report-phone').style.display = has && r.link ? '' : 'none';
  if (!has) { $('report-msg').textContent = ''; return; }
  get.href = r.path;
  get.download = r.name;
  get.textContent = 'Download (' + fmtSize(r.size) + ')';
  if (r.link) $('report-qr').src = '/api/report/' + r.id + '.svg';
  $('report-msg').textContent = 'A report is ready. It is gone in ' +
    (r.minutes > 1 ? r.minutes + ' minutes.' : 'a minute.');
}

async function loadReport() {
  try { showReport(await api('GET', '/api/report')); } catch (e) { /* an older Push Manager has none */ }
}

async function makeReport() {
  const btn = $('report-make');
  if (btn.disabled) return;
  btn.disabled = true;
  showReport(null);
  $('report-msg').textContent = 'Reading the logs...';
  try {
    showReport(await api('POST', '/api/report'));
  } catch (e) {
    $('report-msg').textContent = 'No report was made: ' + e.message;
  }
  btn.disabled = false;
}

function startStatsPolling() {
  loadUpdate();
  loadScript();
  loadVst3();
  loadPluginracks();
  safeLoad();
  loadReport();
  loadStats();
  _statsTimer = setInterval(loadStats, 3000);
}

function stopStatsPolling() {
  if (_statsTimer) { clearInterval(_statsTimer); _statsTimer = null; }
}
async function loadStats() {
  try {
    const s = await api('GET', '/api/stats');
    renderStats(s);
  } catch(e) {
    $('stats-grid').innerHTML = `<div class="empty-state"><strong>Error</strong>${esc(e.message)}</div>`;
  }
}
function fmtBytes(b) {
  if (!b) return '—';
  if (b < 1073741824) return (b/1048576).toFixed(1)+' MB';
  return (b/1073741824).toFixed(2)+' GB';
}
function fmtUptime(s) {
  const h = Math.floor(s/3600), m = Math.floor((s%3600)/60);
  return h > 24 ? Math.floor(h/24)+'d '+(h%24)+'h' : h+'h '+m+'m';
}
function mkBar(pct, warn=75, crit=90, forceCls=null) {
  const cls = forceCls !== null ? forceCls : pct>=crit ? 'crit' : pct>=warn ? 'warn' : '';
  return `<div class="stat-bar-wrap"><div class="stat-bar ${cls}" style="width:${Math.min(pct,100)}%"></div></div>`;
}
function renderStats(s) {
  const rows = [];
  const cpu = typeof s.cpu_percent === 'number' ? s.cpu_percent : 0;
  const procRows = (s.top_procs||[]).map(p =>
    `<div class="stat-proc"><span class="stat-proc-name">${esc(p.name)}</span><span class="stat-proc-cpu">${p.cpu.toFixed(1)}%</span></div>`
  ).join('');
  if (s.live) {
    // Live's own number. A peak of 100 % is sound that breaks up.
    const { average, peak, heaviest } = s.live;
    const most = (heaviest||[]).length ? `<div class="stat-proc"><span class="stat-proc-name">Costs most: ${esc(heaviest.join(', '))}</span></div>` : '';
    rows.push(`<div class="stat-row"><div class="stat-label">Live load</div><div class="stat-body">
      <div class="stat-val">${average.toFixed(0)}% · peak ${peak.toFixed(0)}%</div>${mkBar(average,60,85,peak>=100?'crit':null)}${most}</div></div>`);
  }
  rows.push(`<div class="stat-row"><div class="stat-label">CPU</div><div class="stat-body">
    <div class="stat-val">${cpu.toFixed(1)}%</div>${mkBar(cpu,60,85)}${procRows}</div></div>`);
  if (s.memory) {
    const pct = Math.round(s.memory.used/s.memory.total*100);
    rows.push(`<div class="stat-row"><div class="stat-label">Memory</div><div class="stat-body">
      <div class="stat-val">${fmtBytes(s.memory.used)} / ${fmtBytes(s.memory.total)} · ${pct}%</div>${mkBar(pct)}</div></div>`);
  }
  if (s.disk) {
    const pct = Math.round(s.disk.used/s.disk.total*100);
    rows.push(`<div class="stat-row"><div class="stat-label">Storage</div><div class="stat-body">
      <div class="stat-val">${fmtBytes(s.disk.used)} / ${fmtBytes(s.disk.total)} · ${pct}%</div>${mkBar(pct,80,92)}</div></div>`);
  }
  if (s.temperature !== undefined) {
    rows.push(`<div class="stat-row"><div class="stat-label">Temperature</div><div class="stat-body">
      <div class="stat-val">${esc(String(s.temperature))} °C</div></div></div>`);
  }
  if (s.battery) {
    const pct = s.battery.percent;
    // Blue above 10 %, red at 10 % or less, green when full.
    const cls = pct>=100 ? 'full' : pct<=10 ? 'crit' : '';
    rows.push(`<div class="stat-row"><div class="stat-label">Battery</div><div class="stat-body">
      <div class="stat-val">${pct}% · ${esc(s.battery.status)}${s.battery.minutes_left ? ` · about ${s.battery.minutes_left} min left` : ''}</div>${mkBar(pct,0,0,cls)}</div></div>`);
  }
  if (s.ip_addresses && s.ip_addresses.length) {
    const pwLine = s.hotspot_password
      ? `<div class="stat-val stat-hotspot">Hotspot PW: <span class="hotspot-pw">${esc(s.hotspot_password)}</span></div>`
      : '';
    rows.push(`<div class="stat-row"><div class="stat-label">Network</div><div class="stat-body">
      ${s.ip_addresses.map(ip=>`<div class="stat-val">${esc(ip)}</div>`).join('')}${pwLine}</div></div>`);
  }
  if (s.uptime_seconds) {
    rows.push(`<div class="stat-row"><div class="stat-label">Uptime</div><div class="stat-body">
      <div class="stat-val">${fmtUptime(s.uptime_seconds)}</div></div></div>`);
  }
  $('stats-grid').innerHTML = rows.join('');
  const now = new Date().toLocaleTimeString(undefined,{hour:'2-digit',minute:'2-digit',second:'2-digit'});
  $('stats-refresh').textContent = 'Updated '+now+' · auto-refresh every 3s';
}

// ── Header ─────────────────────────────────────────────────────────────────
function renderHeader() {
  const inDir = S.crumbs.length > 0;
  $('header-sep').style.display = inDir ? '' : 'none';
  $('header-nav').style.display = inDir ? ''  : 'none';
  $('btn-back').className = inDir ? 'visible' : '';

  const nav = $('header-nav');
  nav.innerHTML = '';
  S.crumbs.forEach((c, i) => {
    if (i > 0) {
      const sep = document.createElement('span');
      sep.className = 'crumb-sep'; sep.textContent = '›';
      nav.appendChild(sep);
    }
    const span = document.createElement('span');
    span.className = 'crumb' + (i===S.crumbs.length-1 ? ' active' : '');
    span.textContent = c.name;
    if (i < S.crumbs.length-1) span.onclick = () => { S.crumbs=S.crumbs.slice(0,i+1); loadDir(c.path); };
    nav.appendChild(span);
  });
  nav.scrollLeft = nav.scrollWidth;
}

function goBack() {
  history.back(); // popstate handler does the actual UI change
}

// ── Views ──────────────────────────────────────────────────────────────────
function show(v) {
  $('view-home').style.display    = v==='home'    ? '' : 'none';
  $('view-dir').style.display     = v==='dir'     ? '' : 'none';
  $('view-plugins').style.display = v==='plugins' ? '' : 'none';
  $('view-window').style.display  = v==='window'  ? '' : 'none';
  $('view-stats').style.display   = v==='stats'   ? '' : 'none';
  $('view-display').style.display = v==='display' ? '' : 'none';
  $('view-midi').style.display    = v==='midi'    ? '' : 'none';
  $('view-browser').style.display = v==='browser' ? '' : 'none';
  $('btn-plugins').classList.toggle('active', v==='plugins');
  $('btn-stats').classList.toggle('active', v==='stats');
  $('btn-display').classList.toggle('active', v==='display');
  $('btn-browser').classList.toggle('active', v==='browser');
  document.body.classList.toggle('win-on', v === 'window');
  if (v === 'plugins') startPlugins();         else stopPlugins();
  if (v === 'window')  startWindow();          else stopWindow();
  if (v === 'stats')   startStatsPolling();   else stopStatsPolling();
  if (v === 'display') startDisplayPolling(); else stopDisplayPolling();
  if (v === 'midi')    startMidiStream();      else stopMidiStream();
  if (v === 'browser') brInit();
}

// ── Root cards ─────────────────────────────────────────────────────────────
const ROOT_DESCS = {
  Music: 'Projects, samples and presets',
  Ableton: 'Ableton Live user library',
  Recordings: 'Audio recorded on Push',
};

// loadRoots showed the view already. No show() here: user may be in another view by now.
function renderRoots(roots) {
  const adv = $('adv-toggle'); if (adv) adv.checked = ADV;
  const grid = $('roots-grid');
  grid.innerHTML = '';
  roots.forEach(r => {
    const name = r.name || r.path.split('/').filter(Boolean).pop();
    const btn = document.createElement('button');
    btn.className = 'root-card' + (r.exists?'':' unavailable');
    const icon = r.removable
      ? `<img src="/api/assets/Browser/Sidebar_Computer.png" style="width:22px;opacity:.7;margin-right:10px;flex-shrink:0">`
      : `<img src="/api/assets/Browser/Sidebar_Folder.png" style="width:22px;opacity:.7;margin-right:10px;flex-shrink:0">`;
    btn.innerHTML = `
      ${icon}
      <div class="root-card-body">
        <span class="root-card-name">${esc(name)}</span>
        <span class="root-card-path">${esc(r.exists ? r.path : 'Not available')}</span>
      </div>
      ${r.removable ? `<button class="root-card-eject" title="Unmount">⏏</button>` : ''}
      <span class="root-card-arrow">›</span>`;
    if (r.exists) btn.onclick = () => navigate(r.path, name);
    if (r.removable) {
      btn.querySelector('.root-card-eject').onclick = async e => {
        e.stopPropagation();
        try {
          await api('POST', `/api/unmount?path=${enc(r.path)}`);
          toast('Unmounted '+name, 'success');
          loadRoots(false);
        } catch(err) { toast('Unmount failed: '+err.message, 'error'); }
      };
    }
    grid.appendChild(btn);
  });
}

// ── Skeletons ──────────────────────────────────────────────────────────────
function renderSkeletons() {
  $('file-list').innerHTML = Array.from({length:8}, ()=>`
    <div class="skel-row">
      <div class="skel skel-a"></div>
      <div class="skel skel-b"></div>
    </div>`).join('');
}

// ── Directory render ────────────────────────────────────────────────────────
let _lastEntries = [];

function renderDir(entries) {
  _lastEntries = entries;
  $('upload-bar').classList.add('visible');
  updateSortBar();
  const sorted = sortEntries(entries);
  const fl = $('file-list');
  if (!sorted.length) {
    fl.innerHTML = `<div class="empty-state"><strong>Empty folder</strong>Upload files using the buttons above.</div>`;
    return;
  }

  fl.innerHTML = '';
  // When sorting by date or size, render one flat list; otherwise dirs+files sections
  const useSections = SORT.key === 'name' || SORT.key === 'type';
  const groups = useSections
    ? [{items: sorted.filter(e=>e.is_dir), label:'Folders'},
       {items: sorted.filter(e=>!e.is_dir), label:'Files'}]
    : [{items: sorted, label:''}];

  groups.forEach(({items, label}) => {
    if (!items.length) return;
    const sec = document.createElement('div');
    sec.className = 'list-section';
    if (label) sec.innerHTML = `<div class="list-label">${label}</div>`;

    items.forEach(entry => {
      const ext = (entry.extension||'').toLowerCase();
      const row = document.createElement('div');
      row.className = 'file-row';

      if (entry.is_dir) {
        row.innerHTML = `
          ${iconHTML(entry)}
          <div class="row-info">
            <div class="row-name">${esc(entry.name)}</div>
            ${entry.mod_time ? `<div class="row-meta"><span>${esc(fmtDate(entry.mod_time))}</span></div>` : ''}
          </div>
          <div class="row-actions">
            <button class="act-btn" data-action="copy"   title="Copy">⧉</button>
            <button class="act-btn" data-action="rename" title="Rename">✎</button>
            <button class="act-btn danger" data-action="delete" title="Delete folder">×</button>
            <a class="act-btn" href="/api/download?path=${enc(entry.path)}${advQ()}" download="${esc(entry.name)}.zip" title="Download as ZIP">⤓</a>
          </div>
          <span class="folder-arrow">›</span>`;
        row.querySelector('.row-info').onclick = () => navigate(entry.path, entry.name);
        row.querySelector('[data-action="copy"]').onclick = e => {
          e.stopPropagation(); copyToClip(entry.path, entry.name);
        };
        row.querySelector('[data-action="rename"]').onclick = e => {
          e.stopPropagation(); openRenameSheet(entry.path, entry.name);
        };
        row.querySelector('[data-action="delete"]').onclick = e => {
          e.stopPropagation(); openSheet(entry.path, entry.name, true);
        };
        row.querySelector('a.act-btn').onclick = e => {
          e.stopPropagation(); toast('Zipping "'+entry.name+'"…', 'info');
        };
      } else {
        row.innerHTML = `
          ${iconHTML(entry)}
          <div class="row-info">
            <div class="row-name">${esc(entry.name)}${extBadge(ext)}</div>
            <div class="row-meta">
              ${entry.size ? `<span>${esc(fmtSize(entry.size))}</span>` : ''}
              ${entry.mod_time ? `<span>${esc(fmtDate(entry.mod_time))}</span>` : ''}
            </div>
          </div>
          <div class="row-actions">
            <button class="act-btn" data-action="copy"   title="Copy">⧉</button>
            <button class="act-btn" data-action="rename" title="Rename">✎</button>
            <a class="act-btn" href="/api/download?path=${enc(entry.path)}${advQ()}" download="${esc(entry.name)}" title="Download">↓</a>
            <button class="act-btn danger" data-action="delete" title="Delete">×</button>
          </div>`;
        row.querySelector('.row-info').onclick = () => {
          const a = document.createElement('a');
          a.href = `/api/download?path=${enc(entry.path)}${advQ()}`;
          a.download = entry.name;
          document.body.appendChild(a); a.click(); a.remove();
          toast('Downloading '+entry.name, 'info');
        };
        row.querySelector('[data-action="copy"]').onclick = e => {
          e.stopPropagation(); copyToClip(entry.path, entry.name);
        };
        row.querySelector('[data-action="rename"]').onclick = e => {
          e.stopPropagation(); openRenameSheet(entry.path, entry.name);
        };
        row.querySelector('[data-action="delete"]').onclick = e => {
          e.stopPropagation(); openSheet(entry.path, entry.name, false);
        };
      }
      sec.appendChild(row);
    });
    fl.appendChild(sec);
  });
}

// ── Navigation ─────────────────────────────────────────────────────────────
async function loadRoots(pushHistory=true) {
  S.crumbs=[]; S.path=null;
  if (pushHistory) history.pushState({view:'home'}, '');
  renderHeader(); show('home');
  $('roots-grid').innerHTML = '<div style="padding:32px 0;color:var(--grey-mid);font-size:14px">Loading…</div>';
  try { renderRoots(await api('GET','/api/roots'+advQ(true))); }
  catch(e) { $('roots-grid').innerHTML=`<div class="empty-state"><strong>Connection error</strong>${esc(e.message)}</div>`; }
}

async function navigate(path, name) {
  S.crumbs.push({path, name});
  history.pushState({view:'dir', path, crumbs: JSON.parse(JSON.stringify(S.crumbs))}, '');
  await loadDir(path, false);
}

async function loadDir(path, pushHistory=true) {
  S.path = path;
  if (pushHistory) history.pushState({view:'dir', path, crumbs: JSON.parse(JSON.stringify(S.crumbs))}, '');
  renderHeader(); show('dir');
  $('upload-bar').classList.remove('visible');
  renderSkeletons();
  try {
    const entries = await api('GET', `/api/list?path=${enc(path)}${advQ()}`);
    renderDir(entries);
  } catch(e) {
    $('file-list').innerHTML=`<div class="empty-state"><strong>Error</strong>${esc(e.message)}</div>`;
  }
}

// ── History (browser back/forward) ─────────────────────────────────────────
window.addEventListener('popstate', async e => {
  const state = e.state || {view:'home'};
  if (state.view === 'dir') {
    S.crumbs = state.crumbs || [];
    S.path   = state.path;
    renderHeader(); show('dir');
    $('upload-bar').classList.remove('visible');
    renderSkeletons();
    try {
      const entries = await api('GET', `/api/list?path=${enc(state.path)}${advQ()}`);
      renderDir(entries);
    } catch(err) {
      $('file-list').innerHTML=`<div class="empty-state"><strong>Error</strong>${esc(err.message)}</div>`;
    }
  } else if (state.view === 'plugins') {
    show('plugins');
    $('btn-back').className = 'visible';
    $('header-sep').style.display = 'none';
    $('header-nav').style.display = 'none';
  } else if (state.view === 'window') {
    show('window');
    $('btn-back').className = 'visible';
    $('header-sep').style.display = 'none';
    $('header-nav').style.display = 'none';
  } else if (state.view === 'stats') {
    show('stats');
    $('btn-back').className = 'visible';
    $('header-sep').style.display = 'none';
    $('header-nav').style.display = 'none';
  } else if (state.view === 'display') {
    show('display');
    $('btn-back').className = 'visible';
    $('header-sep').style.display = 'none';
    $('header-nav').style.display = 'none';
  } else if (state.view === 'midi') {
    show('midi');
    $('btn-back').className = 'visible';
    $('header-sep').style.display = 'none';
    $('header-nav').style.display = 'none';
  } else if (state.view === 'browser') {
    show('browser');
    $('btn-back').className = 'visible';
    $('header-sep').style.display = 'none';
    $('header-nav').style.display = 'none';
  } else {
    S.crumbs=[]; S.path=null;
    renderHeader(); show('home');
    if (!$('roots-grid').querySelector('.root-card')) loadRoots(false);
  }
});

// ── Upload ─────────────────────────────────────────────────────────────────
async function uploadFiles(files, isFolder) {
  if (!S.path) { toast('Navigate into a folder first','error'); return; }
  if (!files?.length) return;

  const progress = $('upload-progress');
  const bar      = $('upload-progress-bar');
  progress.classList.add('visible');
  bar.style.width = '0%';

  let done = 0;
  const total = files.length;

  for (const file of files) {
    const fd = new FormData();
    fd.append('file', file);
    // For folder uploads, include relative path to preserve directory structure
    if (isFolder && file.webkitRelativePath) {
      fd.append('relativePath', file.webkitRelativePath);
    }
    try {
      await api('POST', `/api/upload?path=${enc(S.path)}`, fd);
      done++;
      bar.style.width = (done/total*100)+'%';
    } catch(e) { toast('Failed: '+file.name+' — '+e.message,'error'); }
  }

  setTimeout(()=>{ progress.classList.remove('visible'); bar.style.width='0%'; }, 600);

  const label = isFolder ? 'folder' : (total===1?'file':'files');
  toast(`Uploaded ${done} of ${total} ${label}`, done===total?'success':'info');
  await loadDir(S.path);
}

// ── Upload buttons ─────────────────────────────────────────────────────────
$('btn-upload-files').onclick  = () => { if (!S.path) { toast('Navigate into a folder first','info'); return; } $('file-input').click(); };
$('btn-upload-folder').onclick = () => { if (!S.path) { toast('Navigate into a folder first','info'); return; } $('folder-input').click(); };
$('file-input').onchange   = () => { const f=Array.from($('file-input').files);   $('file-input').value='';   uploadFiles(f, false); };
$('folder-input').onchange = () => { const f=Array.from($('folder-input').files); $('folder-input').value=''; uploadFiles(f, true);  };

$('rename-input').addEventListener('keydown', e => {
  if (e.key === 'Enter') doRename();
  if (e.key === 'Escape') closeRenameSheet();
});

// ── Sort bar ───────────────────────────────────────────────────────────────
document.querySelectorAll('.sort-btn').forEach(btn => {
  btn.addEventListener('click', () => {
    const k = btn.dataset.sort;
    if (SORT.key === k) {
      SORT.dir *= -1;
    } else {
      SORT.key = k;
      SORT.dir = k === 'date' ? -1 : 1; // date: newest-first; all others: asc
    }
    if (_lastEntries.length) renderDir(_lastEntries);
  });
});

// ── Display view ───────────────────────────────────────────────────────────
let _dispTimer    = null;
let _dispCanvas   = null;
let _dispCtx      = null;
let _dispLastMode = -1;
let _dispImgData  = null; // last uploaded image as ImageData
let _dispDzBound  = false;
let _dispUiMode   = 'off'; // 'off'|'debug'|'image'|'video'

// ── Video streaming ─────────────────────────────────────────────────────────
let _vidStreaming    = false;
let _vidSource      = null;   // <video> or <img> element
let _vidCanvas      = null;
let _vidCtx         = null;
let _vidQuality     = 0.7;
let _vidFpsCnt      = 0;
let _vidStreamTimer = null;   // 66ms send interval
let _vidFpsTimer    = null;   // 1000ms fps display
let _vidFileBound   = false;

// Draw tab state
let _drawCanvas      = null;
let _drawCtx         = null;
let _drawColor       = '#FF5500';
let _drawSize        = 1;
let _drawEraser      = false;
let _drawPainting    = false;
let _drawLastX       = 0;
let _drawLastY       = 0;
let _drawDirty       = false;
let _drawStreamTimer = null;
let _drawBound       = false;

function showDisplay() {
  history.pushState({view:'display'}, '');
  show('display');
  $('btn-back').className = 'visible';
  $('header-sep').style.display = 'none';
  $('header-nav').style.display = 'none';
  $('btn-display').classList.add('active');
}

// ── MIDI Monitor ────────────────────────────────────────────────────────────
let _midiES        = null;  // EventSource
let _midiCntIn     = 0;
let _midiCntOut    = 0;
let _midiConnected = false;

function showMidi() {
  history.pushState({view:'midi'}, '');
  show('midi');
  $('btn-back').className = 'visible';
  $('header-sep').style.display = 'none';
  $('header-nav').style.display = 'none';
  $('btn-midi').classList.add('active');
}

function midiMsgClass(decoded) {
  if (!decoded) return '';
  const d = decoded.toLowerCase();
  if (d.startsWith('note on'))  return 'note-on';
  if (d.startsWith('note off')) return 'note-off';
  if (d.startsWith('cc'))       return 'cc';
  if (d.startsWith('sysex'))    return 'sysex';
  return '';
}

function midiFilterChanged() { /* no-op: filter applied on ingest */ }

async function midiInterceptChanged() {
  const enabled = $('midi-intercept').checked;
  try {
    await api('POST', '/api/midi/filter', JSON.stringify({enabled}));
    toast(enabled ? 'MIDI intercepted — Live will not receive pad/button events' : 'MIDI intercept off — Live receives all events', enabled ? 'info' : 'success');
  } catch(e) {
    $('midi-intercept').checked = !enabled; // revert
    toast('Intercept failed: ' + esc(e.message), 'error');
  }
}

async function loadMidiInterceptState() {
  try {
    const s = await api('GET', '/api/midi/filter/status');
    if (s && $('midi-intercept')) {
      $('midi-intercept').checked = !!s.enabled;
      if (!s.available) $('midi-intercept').disabled = true;
    }
  } catch(_) {}
}

async function midiForwardChanged() {
  const enabled = $('midi-forward').checked;
  try {
    await api('POST', '/api/midi/forward', JSON.stringify({enabled}));
    toast(enabled ? 'Forwarding MIDI to external port (16:2)' : 'MIDI forwarding off', enabled ? 'info' : 'success');
  } catch(e) {
    $('midi-forward').checked = !enabled;
    toast('Forward failed: ' + esc(e.message), 'error');
  }
}

async function loadMidiForward() {
  try {
    const d = await api('GET', '/api/midi/forward');
    if (d && $('midi-forward')) $('midi-forward').checked = !!d.enabled;
  } catch(_) {}
}

async function loadMidiPorts() {
  try {
    const res = await fetch('/api/midi/ports');
    const ports = res.ok && await res.json();
    const sel = $('midi-port-sel');
    if (!sel || !Array.isArray(ports)) return;
    const prev = sel.value;
    sel.innerHTML = '';
    if (ports.length === 0) {
      // prepared for a system update: the server says so here
      sel.add(new Option(res.headers.get('X-Push-Hack-Note') || 'No readable ports', ''));
      return;
    }
    ports.forEach(p => {
      const opt = document.createElement('option');
      opt.value = JSON.stringify({client: p.client, port: p.port});
      opt.textContent = p.name + ' (' + p.client + ':' + p.port + ')';
      opt.selected = p.active;
      sel.appendChild(opt);
    });
    // If previously selected port still exists, restore selection
    if (prev) {
      for (const opt of sel.options) {
        if (opt.value === prev) { opt.selected = true; break; }
      }
    }
  } catch(_) {}
}

// ── LED control ────────────────────────────────────────────────────────────

function ledTypeChanged() {
  const isNote = $('led-type').value === 'note';
  $('led-cc-label').style.display   = isNote ? 'none' : 'flex';
  $('led-note-label').style.display = isNote ? 'flex' : 'none';
}

async function sendLed() {
  const type = $('led-type').value;
  const ch   = parseInt($('led-channel').value, 10);
  const val  = parseInt($('led-value').value, 10);
  const body = type === 'cc'
    ? { type: 'cc',   channel: ch, cc:   parseInt($('led-cc').value, 10),   value:    val }
    : { type: 'note', channel: ch, note: parseInt($('led-note').value, 10), velocity: val };
  try {
    await api('POST', '/api/midi/led', body);
  } catch(e) {
    toast('LED send failed: ' + esc(e.message), 'error');
  }
}

async function sendLedOff() {
  const type = $('led-type').value;
  const ch   = parseInt($('led-channel').value, 10);
  const body = type === 'cc'
    ? { type: 'cc',   channel: ch, cc:   parseInt($('led-cc').value, 10),   value:    0 }
    : { type: 'note', channel: ch, note: parseInt($('led-note').value, 10), velocity: 0 };
  try {
    await api('POST', '/api/midi/led', body);
  } catch(e) {
    toast('LED off failed: ' + esc(e.message), 'error');
  }
}


// ── LED mode config ─────────────────────────────────────────────────────────

function lcfgModeChanged() {
  const isExclusive = $('lcfg-mode').value === 'exclusive';
  $('lcfg-group-label').style.display = isExclusive ? 'flex' : 'none';
}

function lcfgAnimChanged() {
  const hasAnim = $('lcfg-anim-type').value !== '';
  $('lcfg-anim-speed').style.display      = hasAnim ? '' : 'none';
  $('lcfg-anim-color-label').style.display = hasAnim ? 'flex' : 'none';
}

function parseColor(s) {
  return /^\d+$/.test(s) ? parseInt(s, 10) : s;
}

// ── Palette picker ──────────────────────────────────────────────────────────

let _palette = null; // cached [{index,r,g,b,w,hex}]
let _paletteOpen = false;

async function paletteToggle() {
  _paletteOpen = !_paletteOpen;
  const el = $('palette-picker');
  const btn = $('palette-toggle-btn');
  el.style.display = _paletteOpen ? '' : 'none';
  btn.textContent = _paletteOpen ? 'palette ▴' : 'palette ▾';
  if (_paletteOpen && !_palette) await paletteFetch();
}

async function paletteFetch() {
  $('palette-status').textContent = 'Querying hardware (~1s)…';
  try {
    _palette = await api('GET', '/api/midi/palette');
    paletteRender();
    $('palette-status').textContent = `${_palette.length} entries — hover for index`;
  } catch(e) {
    $('palette-status').textContent = 'Error: ' + e.message;
  }
}

function paletteRender() {
  if (!_palette) return;
  const grid = $('palette-swatches');
  grid.innerHTML = _palette.map(e => {
    // Decide text contrast colour for index label
    const luma = 0.299 * e.r + 0.587 * e.g + 0.114 * e.b;
    const fg = luma > 80 ? '#000' : '#fff';
    return `<div title="${e.index}: ${e.hex}"
      style="width:18px;height:18px;background:${e.hex};border-radius:2px;
             border:1px solid rgba(128,128,128,.25);position:relative;
             display:flex;align-items:center;justify-content:center"
      onmouseenter="$('palette-hover-label').textContent='[${e.index}] ${e.hex}  r=${e.r} g=${e.g} b=${e.b}'"
      onmouseleave="$('palette-hover-label').textContent=''"
      onclick="paletteSelect(${e.index})">
    </div>`;
  }).join('');
}

function paletteSelect(idx) {
  // Set whichever color input is currently relevant
  const lcfgColor = $('lcfg-color');
  if (lcfgColor) lcfgColor.value = idx;
  // Also update the manual send value if visible
  const manualVal = $('led-value');
  if (manualVal) manualVal.value = idx;
}

async function lcfgLoad() {
  try {
    const data = await api('GET', '/api/midi/led/config');
    const configs = data.configs || {};
    const rows = $('lcfg-rows');
    const list = $('lcfg-list');
    const entries = Object.entries(configs);
    if (entries.length === 0) { list.style.display = 'none'; return; }
    list.style.display = '';
    rows.innerHTML = entries
      .sort((a, b) => parseInt(a[0]) - parseInt(b[0]))
      .map(([cc, cfg]) => {
        const group = cfg.group     ? ` <span style="color:var(--grey-mid)">group:${esc(cfg.group)}</span>` : '';
        const anim  = cfg.anim_type ? ` <span style="color:var(--blue)">${esc(cfg.anim_type)}@${esc(cfg.anim_speed)}→${cfg.anim_color}</span>` : '';
        return `<div style="display:flex;align-items:center;gap:8px;padding:2px 0">` +
          `<span style="color:var(--fg);min-width:36px">CC${cc}</span>` +
          `<span style="color:var(--orange)">${esc(cfg.mode)}</span>` +
          `<span style="color:var(--grey-mid)">color:${cfg.color}</span>` +
          group + anim +
          `<button onclick="lcfgDeleteCC(${cc})" style="margin-left:auto;background:none;color:var(--grey-mid);border:none;font-size:11px;cursor:pointer;padding:0 4px">✕</button>` +
          `</div>`;
      }).join('');
  } catch(e) {
    // silent
  }
}

async function lcfgSet() {
  const cc        = parseInt($('lcfg-cc').value, 10);
  const mode      = $('lcfg-mode').value;
  const color     = parseColor($('lcfg-color').value.trim());
  const group     = $('lcfg-group').value.trim();
  const animType  = $('lcfg-anim-type').value;
  const animSpeed = $('lcfg-anim-speed').value;
  const animColor = parseColor($('lcfg-anim-color').value.trim());
  const body = { cc, mode, color };
  if (mode === 'exclusive' && group) body.group = group;
  if (animType) { body.anim_type = animType; body.anim_speed = animSpeed; body.anim_color = animColor; }
  try {
    await api('POST', '/api/midi/led/config', body);
    toast(`CC${cc} → ${mode}${animType ? ' + ' + animType : ''}`, 'success');
    lcfgLoad();
  } catch(e) {
    toast('Config failed: ' + esc(e.message), 'error');
  }
}

async function lcfgClearOne() {
  const cc = parseInt($('lcfg-cc').value, 10);
  try {
    await api('DELETE', '/api/midi/led/config?cc=' + cc);
    toast(`CC${cc} config cleared`, 'info');
    lcfgLoad();
  } catch(e) {
    toast('Clear failed: ' + esc(e.message), 'error');
  }
}

async function lcfgDeleteCC(cc) {
  try {
    await api('DELETE', '/api/midi/led/config?cc=' + cc);
    lcfgLoad();
  } catch(e) {
    toast('Clear failed: ' + esc(e.message), 'error');
  }
}

async function lcfgClearAll() {
  try {
    await api('DELETE', '/api/midi/led/config');
    toast('All LED configs cleared', 'info');
    lcfgLoad();
  } catch(e) {
    toast('Clear all failed: ' + esc(e.message), 'error');
  }
}

// ── MIDI mapping (remap) ─────────────────────────────────────────────────────

let _remapLearning = false;

function remapIsEncoderCC(cc) { return (cc >= 71 && cc <= 79) || cc === 14; }

function remapSrcTypeChanged() {
  $('remap-src-num-label').textContent = $('remap-src-type').value === 'note' ? 'Note#' : 'CC#';
}
function remapOutTypeChanged() {
  $('remap-out-num-label').textContent = $('remap-out-type').value === 'note' ? 'Note#' : 'CC#';
}

function remapLearnToggle() {
  _remapLearning = !_remapLearning;
  const btn = $('remap-learn-btn');
  const st  = $('remap-learn-status');
  if (_remapLearning) {
    btn.textContent = '◉ Listening…';
    btn.style.background = 'var(--orange)';
    st.textContent = 'press/move a Push control';
  } else {
    btn.textContent = '◉ Learn';
    btn.style.background = 'var(--blue)';
    st.textContent = 'or enter manually →';
  }
}

// Called from the MIDI SSE handler for each inbound event while learning.
function remapLearnCapture(ev) {
  const b = ev.data;
  if (!Array.isArray(b) || b.length < 2) return;
  const status = b[0] & 0xF0, ch = b[0] & 0x0F;
  let type, num;
  if (status === 0xB0) { type = 'cc'; num = b[1]; }
  else if (status === 0x90 || status === 0x80) { type = 'note'; num = b[1]; }
  else return; // ignore clock, sysex, aftertouch, etc.
  $('remap-src-type').value = type;
  $('remap-src-ch').value = ch;
  $('remap-src-num').value = num;
  $('remap-relative').checked = (type === 'cc' && remapIsEncoderCC(num));
  remapSrcTypeChanged();
  remapLearnToggle(); // stop listening
  toast(`Learned ${type.toUpperCase()} ${num} (ch ${ch})`, 'success');
}

async function loadRemapOutPorts(selClient, selPort) {
  try {
    const ports = await api('GET', '/api/midi/ports?writable=1');
    const sel = $('remap-out-port');
    if (!sel || !Array.isArray(ports)) return;
    sel.innerHTML = '';
    if (ports.length === 0) {
      sel.innerHTML = '<option value="">No writable ports</option>';
      return;
    }
    ports.forEach(p => {
      const opt = document.createElement('option');
      opt.value = JSON.stringify({client: p.client, port: p.port});
      opt.textContent = p.name + ' (' + p.client + ':' + p.port + ')';
      if (selClient !== undefined && p.client === selClient && p.port === selPort) opt.selected = true;
      sel.appendChild(opt);
    });
  } catch(_) {}
}

async function loadRemapConfig() {
  try {
    const data = await api('GET', '/api/midi/mapping');
    $('remap-enabled').checked = !!data.enabled;
    $('remap-require-intercept').checked = !!data.require_intercept;
    await loadRemapOutPorts(data.out_client, data.out_port);
    remapRenderList(data.mappings || {});
  } catch(_) {}
}

function remapRenderList(mappings) {
  const rows = $('remap-rows');
  const list = $('remap-list');
  const entries = Object.entries(mappings);
  if (entries.length === 0) { list.style.display = 'none'; return; }
  list.style.display = '';
  rows.innerHTML = entries.sort((a, b) => a[0].localeCompare(b[0])).map(([key, m]) => {
    const src = `${m.src_type.toUpperCase()} ${m.src_num} ch${m.src_ch}${m.relative ? ' (rel)' : ''}`;
    const out = `${m.out_type.toUpperCase()} ${m.out_num} ch${m.out_ch} [${m.out_min}–${m.out_max}]`;
    return `<div style="display:flex;align-items:center;gap:8px;padding:2px 0">` +
      `<span style="color:var(--fg)">${esc(src)}</span>` +
      `<span style="color:var(--grey-mid)">→</span>` +
      `<span style="color:var(--orange)">${esc(out)}</span>` +
      `<button onclick="remapDelete('${esc(key)}')" style="margin-left:auto;background:none;color:var(--grey-mid);border:none;font-size:11px;cursor:pointer;padding:0 4px">✕</button>` +
      `</div>`;
  }).join('');
}

function remapSelectedPort() {
  const v = $('remap-out-port').value;
  if (!v) return { client: 0, port: 0 };
  try { return JSON.parse(v); } catch(_) { return { client: 0, port: 0 }; }
}

async function saveRemapConfig() {
  const p = remapSelectedPort();
  try {
    await api('POST', '/api/midi/mapping/config', {
      enabled: $('remap-enabled').checked,
      require_intercept: $('remap-require-intercept').checked,
      out_client: p.client,
      out_port: p.port,
    });
  } catch(e) {
    toast('Remap config failed: ' + esc(e.message), 'error');
  }
}

async function saveRemapMapping() {
  const body = {
    src_type: $('remap-src-type').value,
    src_ch:   parseInt($('remap-src-ch').value, 10) || 0,
    src_num:  parseInt($('remap-src-num').value, 10) || 0,
    relative: $('remap-relative').checked,
    out_type: $('remap-out-type').value,
    out_ch:   parseInt($('remap-out-ch').value, 10) || 0,
    out_num:  parseInt($('remap-out-num').value, 10) || 0,
    out_min:  parseInt($('remap-out-min').value, 10) || 0,
    out_max:  parseInt($('remap-out-max').value, 10) || 0,
  };
  try {
    await api('POST', '/api/midi/mapping', body);
    toast(`Mapped ${body.src_type.toUpperCase()} ${body.src_num} → ${body.out_type.toUpperCase()} ${body.out_num}`, 'success');
    loadRemapConfig();
  } catch(e) {
    toast('Save mapping failed: ' + esc(e.message), 'error');
  }
}

async function remapDelete(key) {
  try {
    await api('DELETE', '/api/midi/mapping?key=' + encodeURIComponent(key));
    loadRemapConfig();
  } catch(e) {
    toast('Delete failed: ' + esc(e.message), 'error');
  }
}

async function remapClearAll() {
  try {
    await api('DELETE', '/api/midi/mapping');
    toast('All mappings cleared', 'info');
    loadRemapConfig();
  } catch(e) {
    toast('Clear all failed: ' + esc(e.message), 'error');
  }
}

async function loadMidiChords() {
  try {
    const chords = await api('GET', '/api/midi/chords');
    const wrap = $('midi-chords');
    const list = $('midi-chords-list');
    if (!wrap || !list || !Array.isArray(chords) || chords.length === 0) return;
    list.innerHTML = chords.map(c =>
      `<span style="margin-right:16px;background:rgba(255,100,60,0.10);border:1px solid rgba(255,100,60,0.25);border-radius:3px;padding:1px 6px">` +
      `${esc(c.description)} <span style="opacity:0.6">(${c.ccs.map(n=>'CC'+n).join('+') })</span></span>`
    ).join('');
    wrap.style.display = '';
  } catch(_) {}
}

async function midiPortChanged() {
  const sel = $('midi-port-sel');
  if (!sel || !sel.value) return;
  try {
    const target = JSON.parse(sel.value);
    await api('POST', '/api/midi/subscribe', JSON.stringify(target));
    clearMidiLog();
    toast('MIDI source → ' + sel.options[sel.selectedIndex].textContent, 'success');
  } catch(e) {
    toast('Port switch failed: ' + esc(e.message), 'error');
  }
}

function appendMidiRow(ev) {
  const dec = ev.decoded || '';
  if ($('midi-hide-sensing').checked && dec === 'Active Sensing') return;
  if ($('midi-hide-sysex').checked   && dec.startsWith('SysEx'))  return;
  if ($('midi-hide-cc').checked      && dec.startsWith('CC '))    return;
  if ($('midi-hide-note').checked    && (dec.startsWith('Note On') || dec.startsWith('Note Off'))) return;
  if ($('midi-hide-chanpres').checked && dec.startsWith('Chan Pres')) return;
  const log = $('midi-log');
  const tsMs = ev.ts_ms != null ? ev.ts_ms.toFixed(0) : (ev.ts_us != null ? (ev.ts_us/1000).toFixed(0) : '?');
  const hex  = (ev.data||[]).map(b => b.toString(16).padStart(2,'0').toUpperCase()).join(' ');
  const cls  = midiMsgClass(ev.decoded);
  const isIn = ev.dir === 'IN';
  if (isIn) { _midiCntIn++;  $('midi-cnt-in').textContent  = _midiCntIn; }
  else       { _midiCntOut++; $('midi-cnt-out').textContent = _midiCntOut; }

  const row = document.createElement('div');
  row.className = 'midi-row';
  row.innerHTML =
    `<span class="midi-ts">${tsMs}</span>` +
    `<span class="midi-dir ${isIn?'in':'out'}">${esc(ev.dir)}</span>` +
    `<span class="midi-hex">${esc(hex)}</span>` +
    `<span class="midi-dec ${cls}">${esc(ev.decoded||'')}</span>`;
  log.appendChild(row);

  // Auto-scroll to bottom
  log.scrollTop = log.scrollHeight;

  // Cap to 500 rows to avoid memory growth
  while (log.children.length > 500) log.removeChild(log.firstChild);
}

function setMidiStatus(connected) {
  _midiConnected = connected;
  const dot = $('midi-dot');
  const txt = $('midi-status-txt');
  if (connected) {
    dot.className = 'midi-dot ok';
    txt.textContent = 'Connected · live';
  } else {
    dot.className = 'midi-dot err';
    txt.textContent = 'Not connected — check /dev/snd/seq and Push3 process';
  }
  $('btn-midi').classList.toggle('active', connected || $('view-midi').style.display !== 'none');
}

function startMidiStream() {
  if (_midiES) return; // already running
  loadMidiInterceptState();
  loadMidiForward();
  loadMidiPorts();
  loadMidiChords();
  lcfgLoad();
  loadRemapConfig();
  _midiES = new EventSource('/api/midi/stream');

  _midiES.addEventListener('connected', e => {
    setMidiStatus(e.data === 'true');
  });

  _midiES.onmessage = e => {
    try {
      const ev = JSON.parse(e.data);
      if (_remapLearning && ev.dir === 'IN') { remapLearnCapture(ev); return; }
      if (ev.dir === 'CHORD') {
        if (ev.decoded && ev.decoded.startsWith('intercept_toggle:')) {
          const enabled = ev.decoded.endsWith(':true');
          if ($('midi-intercept')) $('midi-intercept').checked = enabled;
          toast('Chord: Intercept ' + (enabled ? 'ON' : 'OFF'), 'success');
        }
        return;
      }
      appendMidiRow(ev);
    } catch(_) {}
  };

  _midiES.onerror = () => {
    setMidiStatus(false);
    // EventSource auto-reconnects — don't close it
  };
}

function stopMidiStream() {
  if (_midiES) { _midiES.close(); _midiES = null; }
  $('btn-midi').classList.remove('active');
}

function clearMidiLog() {
  $('midi-log').innerHTML = '';
  _midiCntIn = 0; _midiCntOut = 0;
  $('midi-cnt-in').textContent  = '0';
  $('midi-cnt-out').textContent = '0';
}

function showDispTab(tab) {
  $('dtab-control').style.display = tab === 'control' ? '' : 'none';
  $('dtab-draw').style.display    = tab === 'draw'    ? '' : 'none';
  $('dtab-tabs').style.display    = tab === 'tabs'    ? '' : 'none';
  $('dtab-mirror').style.display  = tab === 'mirror'  ? '' : 'none';
  document.querySelectorAll('.disp-tab').forEach(b =>
    b.classList.toggle('active', b.dataset.tab === tab));
  _mirrorTab = tab === 'mirror';
  if (_mirrorTab) startMirror(); else stopMirror();
  if (tab === 'tabs') { uiTabsDirty = false; loadUITabs(); }
  if (tab === 'draw') {
    initDrawCanvas();
    startDrawStream();
  } else {
    stopDrawStream();
  }
}

// ── Mirror: the screen of the Push, live ─────────────────────────────────────
// One picture after the other, as /api/display/mirror does: the route waits until there is a new one.
// It runs only while the Mirror tab is on the screen: each picture is work for the Push.
let _mirrorTab = false;   // the tab is chosen
let _mirrorStop = null;   // AbortController of the loop that runs

function startMirror() {
  if (_mirrorStop || document.hidden) return;
  const stop = _mirrorStop = new AbortController();
  const ctx = $('mirror-canvas').getContext('2d');
  const wait = ms => new Promise(r => setTimeout(r, ms));
  const say = text => {
    $('mirror-label').textContent = text;
    $('mirror-label').style.display = text ? '' : 'none';
  };
  (async () => {
    let since = 0;
    while (!stop.signal.aborted) {
      try {
        const r = await fetch('/api/display/mirror/frame?since=' + since, {cache: 'no-store', signal: stop.signal});
        if (r.status === 200) {
          const picture = await createImageBitmap(await r.blob());
          if (stop.signal.aborted) return;
          since = r.headers.get('X-Mirror-Seq');
          ctx.drawImage(picture, 0, 0);
          say('');
        } else if (r.status === 204) {
          await wait(16);
        } else {
          // the route says why: no screen of ours, or it is off for a system update
          say((await r.text()).trim().slice(0, 200) || 'No picture (' + r.status + ')');
          await wait(2000);
        }
      } catch (e) {
        if (stop.signal.aborted) return;
        say('No answer from your Push');
        await wait(1000);
      }
    }
  })();
}

function stopMirror() {
  if (_mirrorStop) _mirrorStop.abort();
  _mirrorStop = null;
}

// The link's own click saves what we put into it here.
function saveMirror(link) {
  link.href = $('mirror-canvas').toDataURL('image/png');
}

function startDisplayPolling() {
  if (_mirrorTab) startMirror();
  if (!_dispCanvas) {
    _dispCanvas = $('push-canvas');
    _dispCtx    = _dispCanvas.getContext('2d');
    renderDispCanvas(0); // initial state
  }
  if (!_dispDzBound) {
    _dispDzBound = true;
    const dz = $('drop-zone');
    dz.addEventListener('dragover',  e => { e.preventDefault(); dz.classList.add('drag-over'); });
    dz.addEventListener('dragleave', ()  => dz.classList.remove('drag-over'));
    dz.addEventListener('drop', e => {
      e.preventDefault(); dz.classList.remove('drag-over');
      const f = e.dataTransfer.files[0];
      if (f) uploadDisplayImage(f);
    });
    $('disp-img-input').addEventListener('change', e => {
      if (e.target.files[0]) uploadDisplayImage(e.target.files[0]);
      e.target.value = '';
    });

    // Video drop zone
    const vdz = $('vid-drop-zone');
    vdz.addEventListener('dragover',  e => { e.preventDefault(); vdz.classList.add('drag-over'); });
    vdz.addEventListener('dragleave', ()  => vdz.classList.remove('drag-over'));
    vdz.addEventListener('drop', e => {
      e.preventDefault(); vdz.classList.remove('drag-over');
      const f = e.dataTransfer.files[0];
      if (f) loadVidFile(f);
    });
    $('vid-file-input').addEventListener('change', e => {
      const f = e.target.files[0]; e.target.value = '';
      if (f) loadVidFile(f);
    });
  }
  loadDisplayStatus();
  _dispTimer = setInterval(loadDisplayStatus, 2000);
}

function stopDisplayPolling() {
  if (_dispTimer) { clearInterval(_dispTimer); _dispTimer = null; }
  stopDrawStream();
  stopVideoStream();
  stopMirror();
  $('btn-display').classList.remove('active');
}

async function loadDisplayStatus() {
  try {
    const s = await api('GET', '/api/display/status');
    renderDisplayStatus(s);
  } catch(e) {
    $('disp-dot').className = 'disp-dot err';
    $('disp-status-txt').textContent = 'Error: ' + esc(e.message);
  }
}

function renderDisplayStatus(s) {
  const dot = $('disp-dot');
  const txt = $('disp-status-txt');
  if (!s.connected) {
    dot.className = 'disp-dot err';
    txt.textContent = 'Hook not connected — deploy push-display and restart Push3';
    document.querySelectorAll('.mode-pill').forEach(b => b.classList.remove('active'));
    return;
  }
  dot.className = 'disp-dot ok';
  const names = ['Passthrough', 'Debug overlay', 'Image'];
  txt.textContent = 'Connected · ' + (_dispUiMode === 'video' ? 'Video' : (names[s.mode] || '?')) + ' · frame ' + s.frame_seq;

  // Sync _dispUiMode from server mode if not user-chosen
  if (_dispUiMode === 'off' || _dispUiMode === 'debug' || _dispUiMode === 'image') {
    _dispUiMode = s.mode === 0 ? 'off' : s.mode === 1 ? 'debug' : 'image';
  }

  // Update pill active states
  document.querySelectorAll('.mode-pill').forEach(b => {
    const bm = b.dataset.mode;
    let active;
    if (bm === 'video') {
      active = _dispUiMode === 'video';
    } else {
      active = parseInt(bm) === s.mode && _dispUiMode !== 'video';
    }
    b.classList.toggle('active', active);
  });

  // Show correct content section
  $('disp-upload-section').style.display = (s.mode === 2 && _dispUiMode === 'image') ? '' : 'none';
  $('disp-video-section').style.display  = (_dispUiMode === 'video') ? '' : 'none';

  if (s.mode !== _dispLastMode) {
    _dispLastMode = s.mode;
    renderDispCanvas(s.mode);
  }
}

function renderDispCanvas(mode) {
  const ctx = _dispCtx;
  if (!ctx) return;
  ctx.clearRect(0, 0, 960, 160);
  if (mode === 0) {
    const g = ctx.createLinearGradient(0, 0, 960, 0);
    g.addColorStop(0, '#1c1c1e'); g.addColorStop(1, '#131315');
    ctx.fillStyle = g; ctx.fillRect(0, 0, 960, 160);
    ctx.fillStyle = 'rgba(255,255,255,0.13)';
    ctx.font = '700 14px system-ui'; ctx.textAlign = 'center';
    ctx.fillText('PASSTHROUGH — Ableton Live display active', 480, 85);
  } else if (mode === 1) {
    ctx.fillStyle = '#111'; ctx.fillRect(0, 0, 960, 160);
    ctx.fillStyle = '#FF5500'; ctx.fillRect(0, 0, 960, 14);
    ctx.fillStyle = 'rgba(255,255,255,0.13)';
    ctx.font = '700 14px system-ui'; ctx.textAlign = 'center';
    ctx.fillText('BAR OVERLAY', 480, 95);
  } else if (mode === 2) {
    if (_dispImgData) {
      ctx.putImageData(_dispImgData, 0, 0);
    } else {
      ctx.fillStyle = '#111'; ctx.fillRect(0, 0, 960, 160);
      ctx.fillStyle = 'rgba(255,255,255,0.13)';
      ctx.font = '700 14px system-ui'; ctx.textAlign = 'center';
      ctx.fillText('CUSTOM IMAGE — upload below', 480, 85);
    }
  }
}

let _screenshotUrl = null;
async function captureScreenshot() {
  try {
    const res = await api('GET', '/api/display/screenshot');
    const blob = await res.blob();
    if (_screenshotUrl) URL.revokeObjectURL(_screenshotUrl);
    _screenshotUrl = URL.createObjectURL(blob);
    const img = $('screenshot-preview'), dl = $('screenshot-dl');
    img.src = _screenshotUrl; img.style.display = 'block';
    dl.href = _screenshotUrl; dl.style.display = '';
    if (res.headers.get('X-Display-Mode') !== '2') {
      toast('Display not in takeover — frame may be stale (Push native UI is not captured)', 'info');
    } else {
      toast('Screenshot captured', 'info');
    }
  } catch(e) {
    toast('Screenshot failed: ' + esc(e.message), 'error');
  }
}

async function setDisplayMode(mode) {
  _dispUiMode = mode === 0 ? 'off' : mode === 1 ? 'debug' : 'image';
  stopVideoStream();
  try {
    await api('POST', '/api/display/mode', {mode});
    loadDisplayStatus();
  } catch(e) {
    toast('Mode change failed: ' + esc(e.message), 'error');
  }
}

async function setVideoMode() {
  _dispUiMode = 'video';
  stopDrawStream();
  try {
    await api('POST', '/api/display/mode', {mode: 2});
    loadDisplayStatus();
  } catch(e) {
    toast('Mode change failed: ' + esc(e.message), 'error');
  }
}

function setVidQuality(el) {
  _vidQuality = parseFloat(el.dataset.q);
  document.querySelectorAll('.vid-q-btn').forEach(b => b.classList.toggle('active', b === el));
}

function toggleVideoStream() {
  _vidStreaming ? stopVideoStream() : startVideoStream();
}

function startVideoStream() {
  if (!_vidSource) { toast('Pick a video file first', 'info'); return; }
  if (!_vidCanvas) {
    // Create off-DOM canvas — display:none DOM canvas blocks GPU texture updates
    // in Chrome, causing drawImage to always return frame 0 for video sources.
    _vidCanvas = document.createElement('canvas');
    _vidCanvas.width  = 960;
    _vidCanvas.height = 160;
    _vidCtx = _vidCanvas.getContext('2d');
  }
  _vidStreaming    = true;
  _vidFpsCnt      = 0;
  _vidFramesSent  = 0;
  _vidSending     = false;
  _vidLastSend    = 0;
  if (_vidStreamTimer) clearInterval(_vidStreamTimer);
  if (_vidFpsTimer)    clearInterval(_vidFpsTimer);

  _vidFpsTimer = setInterval(() => {
    const s = $('vid-status');
    if (s) s.textContent = '● Streaming · ' + _vidFpsCnt + ' fps';
    _vidFpsCnt = 0;
  }, 1000);

  const btn = $('vid-start-btn');
  if (btn) btn.textContent = '■ Stop';

  // Always use <video> source — loadVidFile routes everything there.
  // requestVideoFrameCallback fires exactly when a new decoded frame is ready,
  // solving the "drawImage always returns frame 0" issue with hidden canvases.
  if (_vidSource.tagName === 'VIDEO') {
    const vid = _vidSource;
    vid.play().catch(e => vidStatus('Play error: ' + e.message));
    // requestVideoFrameCallback fires exactly when a new decoded frame is
    // available — avoids "drawImage always returns frame 0" on hidden canvas.
    if ('requestVideoFrameCallback' in vid) {
      function rvfcLoop() {
        if (!_vidStreaming) return;
        sendVideoFrame();
        vid.requestVideoFrameCallback(rvfcLoop);
      }
      vid.requestVideoFrameCallback(rvfcLoop);
    } else {
      // rAF fallback — fires after compositor updates video frame
      function rafVidLoop() {
        if (!_vidStreaming) return;
        sendVideoFrame();
        requestAnimationFrame(rafVidLoop);
      }
      requestAnimationFrame(rafVidLoop);
    }
  }
}

function stopVideoStream() {
  _vidStreaming = false;
  if (_vidStreamTimer) { clearInterval(_vidStreamTimer); _vidStreamTimer = null; }
  if (_vidFpsTimer)    { clearInterval(_vidFpsTimer);    _vidFpsTimer    = null; }
  _vidSending = false;
  const btn = $('vid-start-btn');
  if (btn) btn.textContent = '▶ Start';
  const s = $('vid-status');
  if (s && _vidSource) s.textContent = 'Stopped';
}

function loadVidFile(f) {
  stopVideoStream();
  const url = URL.createObjectURL(f);
  const vidEl = $('vid-el');
  vidEl.onloadeddata = () => { $('vid-status').textContent = f.name + ' · ready'; };
  vidEl.src = url;
  vidEl.load();
  vidEl.style.display = '';
  _vidSource = vidEl;
  $('vid-status').textContent = 'Loading…';
}

let _vidSending = false;
let _vidFramesSent = 0;
let _vidLastSend = 0;
function vidStatus(msg) { const s = $('vid-status'); if (s) s.textContent = msg; }
function sendVideoFrame() {
  if (!_vidStreaming || !_vidSource || _vidSending) return;
  // Rate-limit: cap at ~15fps regardless of how fast RVFC/rAF fires
  const now = performance.now();
  if (now - _vidLastSend < 60) return;
  _vidLastSend = now;
  // Source must have decoded a frame
  if (_vidSource.tagName === 'VIDEO' && _vidSource.readyState < 2) {
    vidStatus('Waiting for video… (readyState=' + _vidSource.readyState + ')');
    return;
  }
  _vidSending = true;
  // createImageBitmap forces a full async snapshot of the element's current
  // rendered frame — bypasses Chrome's GPU texture caching that causes
  // drawImage(_vidSource) to always return frame 0 on off-DOM canvases.
  createImageBitmap(_vidSource).then(bitmap => {
    _vidCtx.drawImage(bitmap, 0, 0, 960, 160);
    bitmap.close();
    _vidCanvas.toBlob(blob => {
      if (!blob) { vidStatus('toBlob returned null'); _vidSending = false; return; }
      _vidFramesSent++;
      const fd = new FormData();
      fd.append('image', blob, 'frame.jpg');
      fetch('/api/display/image', {method: 'POST', body: fd})
        .then(r => {
          if (!r.ok) { vidStatus('Server error ' + r.status + ' (sent ' + _vidFramesSent + ')'); }
          else _vidFpsCnt++;
        })
        .catch(e => { vidStatus('Network error: ' + e.message); })
        .finally(() => { _vidSending = false; });
    }, 'image/jpeg', _vidQuality);
  }).catch(e => { vidStatus('Frame capture error: ' + e.message); _vidSending = false; });
}

async function uploadDisplayImage(file) {
  const info = $('disp-upload-info');
  info.textContent = 'Uploading…';
  // Local preview immediately
  const reader = new FileReader();
  reader.onload = ev => {
    const img = new Image();
    img.onload = () => {
      if (!_dispCtx) return;
      _dispCtx.clearRect(0, 0, 960, 160);
      _dispCtx.drawImage(img, 0, 0, 960, 160);
      _dispImgData  = _dispCtx.getImageData(0, 0, 960, 160);
      _dispLastMode = 2; // force canvas to re-show on next status render
    };
    img.src = ev.target.result;
  };
  reader.readAsDataURL(file);
  // Upload to Push — set mode=2 first so the frame is shown immediately
  await api('POST', '/api/display/mode', {mode: 2}).catch(() => {});
  const fd = new FormData();
  fd.append('image', file);
  try {
    const r = await fetch('/api/display/image', {method:'POST', body:fd});
    if (!r.ok) throw new Error(await r.text());
    const res = await r.json();
    info.textContent = '✓ ' + file.name + ' → ' + res.size + ' (' + res.format.toUpperCase() + ')';
    loadDisplayStatus();
  } catch(e) {
    info.textContent = 'Upload failed: ' + esc(e.message);
    toast('Upload failed: ' + esc(e.message), 'error');
  }
}

// ── Draw tab ────────────────────────────────────────────────────────────────
function initDrawCanvas() {
  if (_drawBound) return;
  _drawBound = true;
  _drawCanvas = $('draw-canvas');
  _drawCtx    = _drawCanvas.getContext('2d');
  // Start with black background
  _drawCtx.fillStyle = '#000';
  _drawCtx.fillRect(0, 0, 960, 160);

  function pos(e) {
    const r = _drawCanvas.getBoundingClientRect();
    return {
      x: Math.round((e.clientX - r.left) / r.width  * 960),
      y: Math.round((e.clientY - r.top)  / r.height * 160)
    };
  }
  function stroke(x, y, first) {
    const ctx = _drawCtx;
    const col = _drawEraser ? '#000000' : _drawColor;
    const w   = _drawEraser ? _drawSize * 5 : _drawSize * 2;
    if (first) {
      ctx.beginPath();
      ctx.arc(x, y, w / 2, 0, Math.PI * 2);
      ctx.fillStyle = col;
      ctx.fill();
    } else {
      ctx.beginPath();
      ctx.moveTo(_drawLastX, _drawLastY);
      ctx.lineTo(x, y);
      ctx.strokeStyle = col;
      ctx.lineWidth   = w;
      ctx.lineCap     = 'round';
      ctx.lineJoin    = 'round';
      ctx.stroke();
    }
    _drawLastX = x; _drawLastY = y;
    _drawDirty = true;
  }

  _drawCanvas.addEventListener('mousedown', e => {
    _drawPainting = true;
    const p = pos(e); stroke(p.x, p.y, true);
  });
  _drawCanvas.addEventListener('mousemove', e => {
    if (!_drawPainting) return;
    const p = pos(e); stroke(p.x, p.y, false);
  });
  _drawCanvas.addEventListener('mouseup',    () => { _drawPainting = false; });
  _drawCanvas.addEventListener('mouseleave', () => { _drawPainting = false; });

  _drawCanvas.addEventListener('touchstart', e => {
    e.preventDefault();
    _drawPainting = true;
    const t = e.touches[0], p = pos(t); stroke(p.x, p.y, true);
  }, {passive: false});
  _drawCanvas.addEventListener('touchmove', e => {
    e.preventDefault();
    if (!_drawPainting) return;
    const t = e.touches[0], p = pos(t); stroke(p.x, p.y, false);
  }, {passive: false});
  _drawCanvas.addEventListener('touchend', e => {
    e.preventDefault(); _drawPainting = false;
  }, {passive: false});
}

function setDrawColor(el) {
  _drawColor  = el.dataset.color;
  _drawEraser = false;
  document.querySelectorAll('.draw-swatch').forEach(s => s.classList.remove('active'));
  el.classList.add('active');
  $('draw-eraser-btn').classList.remove('active');
}

function setDrawSize(el) {
  _drawSize = parseInt(el.dataset.size);
  document.querySelectorAll('.draw-size-btn').forEach(s => s.classList.remove('active'));
  el.classList.add('active');
}

function toggleDrawEraser() {
  _drawEraser = !_drawEraser;
  $('draw-eraser-btn').classList.toggle('active', _drawEraser);
  document.querySelectorAll('.draw-swatch').forEach(s => s.classList.remove('active'));
}

function clearDrawCanvas() {
  if (!_drawCtx) return;
  _drawCtx.fillStyle = '#000';
  _drawCtx.fillRect(0, 0, 960, 160);
  _drawDirty = true;
}

function startDrawStream() {
  if (_drawStreamTimer) return;
  api('POST', '/api/display/mode', {mode: 2}).catch(() => {});
  _drawStreamTimer = setInterval(flushDrawFrame, 100);
}

function stopDrawStream() {
  if (_drawStreamTimer) { clearInterval(_drawStreamTimer); _drawStreamTimer = null; }
  const el = $('draw-live-status');
  if (el) { el.textContent = '—'; el.className = ''; }
}

let _drawFlushing = false;
async function flushDrawFrame() {
  if (!_drawDirty || !_drawCanvas || _drawFlushing) return;
  _drawDirty   = false;
  _drawFlushing = true;
  const status = $('draw-live-status');
  _drawCanvas.toBlob(async blob => {
    try {
      const fd = new FormData();
      fd.append('image', blob, 'draw.jpg');
      const r = await fetch('/api/display/image', {method:'POST', body:fd});
      if (r.ok) {
        if (status) { status.textContent = '● LIVE'; status.className = 'on'; }
      } else {
        if (status) { status.textContent = 'ERR'; status.className = ''; }
      }
    } catch(e) {
      if (status) { status.textContent = 'ERR'; status.className = ''; }
    } finally {
      _drawFlushing = false;
    }
  }, 'image/jpeg', 0.7);
}

// ── Browser (preset browser) ────────────────────────────────────────────────
const BR = { q:'', cat:'', device:'', source:'', rack:'', fav:false, tag:'', type:'', subtype:'', facetsLoaded:false, devByCat:{}, allDevices:[], sampleSources:[] };
// Categories whose .adg racks get a dedicated dropdown entry (Drums are already
// rack-only). The dropdown value "<cat>|rack" selects category + racks-only.
const BR_RACK_LABEL = { 'Instruments':'Instrument Racks', 'Audio Effects':'Audio Effect Racks', 'MIDI Effects':'MIDI Effect Racks' };
// Split a category dropdown value into {cat, rack} (rack='' or 'rack').
function brParseCat(v) {
  if (v && v.endsWith('|rack')) return { cat: v.slice(0, -5), rack: 'rack' };
  return { cat: v, rack: '' };
}
let _brSearchTimer = null;
const BR_CAP = 300; // max rows rendered at once

function showBrowser() {
  history.pushState({view:'browser'}, '');
  show('browser');
  $('btn-back').className = 'visible';
  $('header-sep').style.display = 'none';
  $('header-nav').style.display = 'none';
}

async function brInit() {
  plReload();
  if (!BR.facetsLoaded) {
    try {
      const f = await api('GET', '/api/presets/facets');
      BR.devByCat = f.devices_by_category || {};
      BR.allDevices = f.devices || [];
      BR.sampleSources = f.sources || [];
      const cat = $('br-category');
      let catOpts = '<option value="">All categories</option>';
      (f.categories||[]).forEach(c => {
        catOpts += `<option value="${esc(c)}">${esc(c)}</option>`;
        // Offer racks of this category as an explicit pick (value "<cat>|rack").
        if (BR_RACK_LABEL[c]) catOpts += `<option value="${esc(c)}|rack">${esc(BR_RACK_LABEL[c])}</option>`;
      });
      cat.innerHTML = catOpts;
      brPopulateDevices('');
      const srcOpts = '<option value="">Packs</option>' +
        (f.sources||[]).map(s => `<option value="${esc(s)}">${esc(s)}</option>`).join('');
      $('br-source').innerHTML = srcOpts;
      $('br-source-sample').innerHTML = srcOpts;
      renderBrSubtypeChips(f.sample_subtypes||[]);
      renderBrTagChips(f.tags||[]);
      BR.facetsLoaded = true;
    } catch(e) { /* index may still be building */ }
  }
  brReload();
}

function brSetType(t) {
  BR.type = t;
  BR.subtype = '';
  // Update type button active states
  ['', 'preset', 'sample', 'plugin'].forEach(v => {
    const btn = $('br-type-' + (v||'all'));
    if (btn) btn.classList.toggle('active', v === t);
  });
  // Show/hide preset vs sample filter rows. The Plugins view has its own
  // list and only uses the search box.
  const isSample = t === 'sample';
  const isPlugin = t === 'plugin';
  $('br-preset-filters').style.display = (isSample || isPlugin) ? 'none' : 'flex';
  $('br-sample-filters').style.display = isSample ? 'flex' : 'none';
  $('br-subtypes').style.display = isSample ? 'flex' : 'none';
  $('br-tags').style.display = isPlugin ? 'none' : 'flex';
  $('browser-list').style.display = isPlugin ? 'none' : '';
  $('pl-box').style.display = isPlugin ? '' : 'none';
  // Reset subtype chip active states
  document.querySelectorAll('#br-subtypes .br-chip').forEach(c => c.classList.remove('active'));
  brReload();
}

function renderBrSubtypeChips(subtypes) {
  $('br-subtypes').innerHTML = subtypes.map(t =>
    `<span class="br-chip${BR.subtype===t?' active':''}" onclick="brToggleSubtype('${esc(t)}')">${esc(t)}</span>`
  ).join('');
}

function brToggleSubtype(t) {
  BR.subtype = (BR.subtype === t) ? '' : t;
  document.querySelectorAll('#br-subtypes .br-chip').forEach(c =>
    c.classList.toggle('active', c.textContent === BR.subtype));
  brReload();
}

function brPopulateDevices(cat) {
  const devs = cat ? (BR.devByCat[cat] || []) : BR.allDevices;
  $('br-device').innerHTML = '<option value="">All devices</option>' +
    devs.map(d => `<option value="${esc(d)}">${esc(d)}</option>`).join('');
}

function brCategoryChange() {
  const cat = brParseCat($('br-category').value).cat;
  const prevDev = $('br-device').value;
  brPopulateDevices(cat);
  // restore device selection if still valid in new list
  const opt = $('br-device').querySelector(`option[value="${cssEsc(prevDev)}"]`);
  if (opt) $('br-device').value = prevDev;
  brReload();
}

function renderBrTagChips(tags) {
  $('br-tags').innerHTML = tags.map(t =>
    `<span class="br-chip${BR.tag===t?' active':''}" onclick="brToggleTag('${esc(t)}')">${esc(t)}</span>`
  ).join('');
}

function brSearchInput() {
  clearTimeout(_brSearchTimer);
  _brSearchTimer = setTimeout(brReload, 200);
}

function brToggleFav() {
  BR.fav = !BR.fav;
  $('br-fav').classList.toggle('active', BR.fav);
  $('br-fav-sample').classList.toggle('active', BR.fav);
  brReload();
}

function brToggleTag(t) {
  BR.tag = (BR.tag === t) ? '' : t;
  document.querySelectorAll('#br-tags .br-chip').forEach(c =>
    c.classList.toggle('active', c.textContent === BR.tag));
  brReload();
}

async function brReload() {
  BR.q      = $('br-search').value.trim();
  if (BR.type === 'plugin') { plRender(); return; }
  const isSample = BR.type === 'sample';
  const pc = brParseCat(isSample ? '' : $('br-category').value);
  BR.cat    = pc.cat;
  BR.rack   = pc.rack;
  BR.device = isSample ? '' : $('br-device').value;
  BR.source = isSample ? $('br-source-sample').value : $('br-source').value;
  const qs = new URLSearchParams();
  if (BR.q)       qs.set('q', BR.q);
  if (BR.cat)     qs.set('filter', BR.cat);
  if (BR.device)  qs.set('device', BR.device);
  if (BR.source)  qs.set('source', BR.source);
  if (BR.rack)    qs.set('rack', BR.rack);
  if (BR.fav)     qs.set('fav', '1');
  if (BR.tag)     qs.set('tag', BR.tag);
  if (BR.type)    qs.set('type', BR.type);
  if (BR.subtype) qs.set('subtype', BR.subtype);
  try {
    const r = await api('GET', '/api/presets?' + qs.toString());
    renderBrowserList(r.presets || [], r.count, r.total);
  } catch(e) {
    $('browser-list').innerHTML = `<div class="empty-state"><strong>Error</strong>${esc(e.message)}</div>`;
  }
}

function brIcon(p) {
  if (p.type === 'sample') return 'Audio.png';
  if (p.category === 'Drums') return 'Browser_DrumRack.png';
  if (p.category === 'Audio Effects') return p.is_rack ? 'Browser_AudioEffectRack.png' : 'Browser_AudioEffectPreset.png';
  if (p.category === 'MIDI Effects')  return p.is_rack ? 'Browser_MidiEffectRack.png'  : 'Browser_MidiEffectPreset.png';
  if (p.category === 'Instruments')   return p.is_rack ? 'Browser_InstrumentRack.png'  : 'Browser_InstrumentPreset.png';
  return 'PresetDevice.png';
}

function renderBrowserList(presets, count, total) {
  const label = BR.type === 'sample' ? 'sample' : BR.type === 'preset' ? 'preset' : 'item';
  $('br-count').textContent = count > BR_CAP
    ? `showing ${BR_CAP} of ${count} ${label}s (${total} total)`
    : `${count} ${label}${count===1?'':'s'} (${total} total)`;
  if (!presets.length) {
    $('browser-list').innerHTML = `<div class="empty-state"><strong>No results</strong>Adjust filters or press Refresh.</div>`;
    return;
  }
  const rows = presets.slice(0, BR_CAP).map(p => {
    const tags = (p.tags||[]).map(t =>
      `<span class="br-tag">${esc(t)}<b onclick="brRemoveTag('${esc(p.path)}','${esc(t)}')">✕</b></span>`).join('');
    const metaParts = p.type === 'sample'
      ? [p.sample_subtype, p.source].filter(Boolean)
      : [p.device, p.source].filter(Boolean);
    const meta = metaParts.map(esc).join(' · ');
    return `<div class="br-row" data-path="${esc(p.path)}">
      <img class="br-icon" src="/api/assets/Browser/${brIcon(p)}" onerror="this.style.visibility='hidden'">
      <div style="flex:1;min-width:0">
        <div class="br-name">${esc(p.name)}</div>
        <div class="br-meta">${meta}${tags?'  ':''}${tags}<button class="br-addtag" onclick="brAddTag('${esc(p.path)}')">+ tag</button></div>
      </div>
      <button class="br-star${p.favourite?' on':''}" title="Favourite" onclick="brSetFav('${esc(p.path)}',${!p.favourite},this)">${p.favourite?'★':'☆'}</button>
      <button class="br-load" onclick="brLoad('${esc(p.name)}','${esc(p.category)}','${esc(p.type||'')}')">Load</button>
    </div>`;
  }).join('');
  $('browser-list').innerHTML = rows;
}

async function brSetFav(path, fav, btn) {
  try {
    await api('POST', '/api/presets/meta', {path, favourite: fav});
    btn.classList.toggle('on', fav);
    btn.textContent = fav ? '★' : '☆';
    btn.setAttribute('onclick', `brSetFav('${path.replace(/'/g,"\\'")}',${!fav},this)`);
    if (BR.fav) brReload(); // may drop out of the favourites view
  } catch(e) { toast('Failed: '+e.message, 'error'); }
}

async function brAddTag(path) {
  const t = (prompt('Add tag:')||'').trim();
  if (!t) return;
  try {
    const row = document.querySelector(`.br-row[data-path="${cssEsc(path)}"]`);
    const cur = brRowTags(row);
    if (cur.includes(t)) return;
    const r = await api('POST', '/api/presets/meta', {path, tags: [...cur, t]});
    BR.facetsLoaded = false; // new tag may extend the facet list
    brReload(); brInit();
  } catch(e) { toast('Failed: '+e.message, 'error'); }
}

async function brRemoveTag(path, tag) {
  try {
    const row = document.querySelector(`.br-row[data-path="${cssEsc(path)}"]`);
    const cur = brRowTags(row).filter(t => t !== tag);
    await api('POST', '/api/presets/meta', {path, tags: cur});
    brReload();
  } catch(e) { toast('Failed: '+e.message, 'error'); }
}

function brRowTags(row) {
  if (!row) return [];
  return [...row.querySelectorAll('.br-tag')].map(s => s.firstChild.textContent.trim());
}
function cssEsc(s){ return s.replace(/(["\\])/g,'\\$1'); }

async function brLoad(name, category, type) {
  try {
    await api('POST', '/api/live/load', {name, category, type: type||''});
    toast('Loaded "'+name+'" onto the selected track', 'success');
  } catch(e) { toast('Load failed: '+e.message, 'error'); }
}

// ── Plugins (VST3) ─────────────────────────────────────────────────────────
// Push's own browser hides plugins; PushHack lists and loads them. Each
// plugin loads with its default patch, or with one of its indexed presets.
// Plugins sit in folders (/data/push-hack/plugin-folders.json, built by
// push-manager): PL.tree is the folder tree, PL.path the open folder, PL.list
// the flat list that search and loading use.
let PL = { list: [], tree: null, path: [], note: '', error: '' };

async function plReload() {
  try {
    const [flat, tree] = await Promise.all([
      api('GET', '/api/live/plugins'), api('GET', '/api/live/plugin-tree')]);
    if (!flat.ok) throw new Error(flat.error || 'failed');
    if (!tree.ok) throw new Error(tree.error || 'failed');
    PL.list = flat.plugins || [];
    PL.tree = tree.tree;
    PL.note = tree.note || '';
    PL.error = '';
    if (!plNode()) PL.path = [];
  } catch (e) {
    PL.list = [];
    PL.tree = null;
    PL.path = [];
    PL.error = 'PushHack not answering (is it selected in Live, and is Live restarted?).';
  }
  plRender();
}

// The open folder, or null when the path is stale.
function plNode() {
  let n = PL.tree;
  for (const name of PL.path) n = n && (n.folders || []).find(f => f.name === name);
  return n || null;
}

function plCount(n) {
  return (n.plugins || []).length + (n.folders || []).reduce((c, f) => c + plCount(f), 0);
}

function plOpen(k) { const f = plNode().folders[k]; PL.path.push(f.name); plRender(); }
function plUp(depth) { PL.path = PL.path.slice(0, depth); plRender(); }

// A server error comes back as the JSON body in the Error message.
function plErr(e) {
  try { return JSON.parse(e.message).error || e.message; } catch (_) { return e.message; }
}

// Ask for folders, "Airwindows/Reverb", and add the plugin to them.
async function plAddToFolder(i) {
  const p = PL.list[i];
  if (!p) return;
  const v = prompt('Put "' + p.name + '" in these folders, separated by "/" (example: Airwindows/Reverb). ' +
    'Letters, digits and punctuation only, no accents.', PL.path.join('/'));
  if (v === null) return;
  const path = v.split('/').map(x => x.trim()).filter(Boolean);
  if (!path.length) return;
  try {
    await api('POST', '/api/live/plugin-folders/add', {plugin: p.name, path});
    toast('"' + p.name + '" is in ' + path.join(' / '), 'success');
    await plReload();
  } catch (e) { toast('Folder failed: ' + plErr(e), 'error'); }
}

async function plRemoveFromFolder(i) {
  const p = PL.list[i];
  if (!p || !PL.path.length) return;
  try {
    await api('POST', '/api/live/plugin-folders/remove', {plugin: p.name, path: PL.path});
    toast('"' + p.name + '" is out of ' + PL.path.join(' / '), 'success');
    await plReload();
  } catch (e) { toast('Remove failed: ' + plErr(e), 'error'); }
}

// One plugin row. i is the index in PL.list. Remove shows inside a folder.
const PL_ICON = 'width:22px;opacity:.7;margin-right:10px;flex-shrink:0';
function plRow(p, i, inFolder) {
  return `
    <div class="br-row">
      <img src="${BASE}Browser_VST3Effect.png" style="${PL_ICON}" alt="">
      <div style="flex:1;min-width:0">
        <div class="br-name">${esc(p.name)}</div>
        <div class="br-meta">${esc(p.vendor || '')}</div>
      </div>
      ${(p.presets || []).length ? `<select class="br-sel" id="pl-preset-${i}">
        ${p.presets.map((n, k) => `<option value="${k}">${esc(n)}</option>`).join('')}
      </select><button class="br-load" onclick="plLoad(${i}, true)">Load preset</button>` : ''}
      <button class="br-load" onclick="plLoad(${i}, false)">Load</button>
      <button class="br-sel" onclick="plAddToFolder(${i})" title="Put this plugin in a folder">Folder...</button>
      ${inFolder ? `<button class="br-sel" onclick="plRemoveFromFolder(${i})" title="Take this plugin out of the open folder">Remove</button>` : ''}
    </div>`;
}

// No search text: the open folder (sub-folders, then plugins). With search
// text: a flat list over every plugin, matching plugin name, vendor or any
// preset name.
function plRender() {
  $('br-count').textContent = '';
  const q = $('br-search').value.trim().toLowerCase();
  // First index wins, like plugintree.Build, so a name used twice maps to the plugin the tree holds.
  const byName = new Map();
  PL.list.forEach((p, i) => { if (!byName.has(p.name)) byName.set(p.name, i); });
  const node = plNode();
  let html = '', crumb = '';
  if (q) {
    const shown = PL.list.map((p, i) => ({p, i})).filter(({p}) =>
      p.name.toLowerCase().includes(q) || (p.vendor || '').toLowerCase().includes(q) ||
      (p.presets || []).some(n => n.toLowerCase().includes(q)));
    $('pl-note').textContent = PL.error || PL.note ||
      shown.length + ' of ' + PL.list.length + ' plugins';
    html = shown.map(({p, i}) => plRow(p, i, false)).join('');
  } else {
    $('pl-note').textContent = PL.error || PL.note ||
      (PL.list.length ? PL.list.length + ' plugins' :
        'No plugins scanned. See docs/vst3-on-push3.md to turn on VST3 scanning.');
    if (node) {
      crumb = ['<span style="cursor:pointer;text-decoration:underline" onclick="plUp(0)">Plugins</span>']
        .concat(PL.path.map((name, d) =>
          `<span style="cursor:pointer;text-decoration:underline" onclick="plUp(${d + 1})">${esc(name)}</span>`))
        .join(' / ');
      html = (node.folders || []).map((f, k) => `
        <div class="br-row" style="cursor:pointer" onclick="plOpen(${k})">
          <img src="${BASE}Sidebar_Folder.png" style="${PL_ICON}" alt="">
          <div style="flex:1;min-width:0"><div class="br-name">${esc(f.name)}</div></div>
          <div class="br-meta">${plCount(f)}</div>
        </div>`).join('') +
        (node.plugins || []).filter(p => byName.has(p.name))
          .map(p => plRow(p, byName.get(p.name), PL.path.length > 0)).join('');
    }
  }
  $('pl-crumb').innerHTML = crumb;
  $('pl-list').innerHTML = html;
}

async function plLoad(i, withPreset) {
  const p = PL.list[i];
  if (!p) return;
  const preset = withPreset ? p.presets[$('pl-preset-' + i).value] : '';
  try {
    const r = await api('POST', '/api/live/load', {name: p.name, type: 'plugin', preset});
    if (r && r.ok === false) throw new Error(r.error || 'bridge unreachable');
    toast('Loaded "' + p.name + (preset ? ' / ' + preset : '') + '" onto the selected track', 'success');
  } catch (e) { toast('Load failed: ' + e.message, 'error'); }
}

async function brRefresh() {
  toast('Rescanning presets…', 'info');
  try {
    const r = await api('POST', '/api/presets/refresh');
    BR.facetsLoaded = false;
    await brInit();
    toast(`Indexed ${r.count} presets`, 'success');
  } catch(e) { toast('Refresh failed: '+e.message, 'error'); }
}

// The preset Browser tab needs the PushHack Remote Script — hide its button
// until the script is in the User Library, same live-checked model as the
// Shadow UI's own tabs.
async function refreshOptionalFeatures() {
  let script = null;
  try { script = await api('GET', '/api/live/script'); } catch (e) { return; }
  $('btn-browser').style.display = script.installed ? '' : 'none';
  loadUITabs();
}

// ── UI entries: Shadow UI tabs + web menu bar ──────────────────────────────
// One ordered list, two switches per entry, served by /api/ui/tabs. The same
// list drives the header links here and the tab strip on Push's screen — see
// daemon/src/screen/tabs.rs.
let UITABS = { entries: [], max: 8, port_conflicts: {} };
let uiTabsDirty = false; // unsaved edits — the 10s poll must not clobber them

async function loadUITabs() {
  if (uiTabsDirty) return;
  try { UITABS = await api('GET', '/api/ui/tabs'); } catch (e) { return; }
  renderUITabs();
  renderHackLinks();
}

async function saveUITabs() {
  // device_view only where the app offers one: absent keeps the default (on)
  const body = UITABS.entries.map(e => ({id: e.id, shadow: !!e.shadow, web: !!e.web,
    star: !!e.star, super: !!e.super,
    device_view: e.has_device_view ? !!e.device_view : undefined}));
  $('tabs-msg').textContent = 'Saving…';
  try {
    UITABS = await api('POST', '/api/ui/tabs', body);
    uiTabsDirty = false;
    $('tabs-msg').textContent = 'Saved — Push updates immediately.';
  } catch (e) {
    $('tabs-msg').textContent = 'Save failed: ' + e.message;
    return;
  }
  renderUITabs();
  renderHackLinks();
}

// Move an entry one slot up or down. Reordering is a pair of buttons rather
// than drag-and-drop: this page gets used on a phone next to the hardware.
function moveUITab(i, delta) {
  const j = i + delta;
  if (j < 0 || j >= UITABS.entries.length) return;
  const e = UITABS.entries;
  [e[i], e[j]] = [e[j], e[i]];
  uiTabsDirty = true;
  renderUITabs();
}

function renderUITabs() {
  const max = UITABS.max || 8;
  const conflicts = Object.entries(UITABS.port_conflicts || {});
  $('tabs-warn').innerHTML = conflicts.length
    ? conflicts.map(([port, ids]) =>
        `<div class="tabs-warn-row">Port ${esc(port)} is claimed by ` +
        `${ids.map(esc).join(', ')} — only one of them can be running. ` +
        `Fix the <code>port</code> in one add-on's <code>hack.json</code>, or remove it.</div>`
      ).join('')
    : '';
  let shadowCount = 0;
  $('tabs-list').innerHTML = UITABS.entries.map((e, i) => {
    // An entry past the 8th switched-on Shadow tab is config the hardware
    // cannot show — say so instead of letting it silently do nothing.
    let over = false;
    if (e.has_shadow && e.shadow && e.shadow_available) {
      shadowCount++;
      over = shadowCount > max;
    }
    const clash = (e.port_conflict || []).length
      ? `port ${e.port} also claimed by ${e.port_conflict.map(esc).join(', ')}`
      : '';
    // In Push Hack Home: an app (hack.json "surface"), or a Shadow tab.
    const inHome = e.has_app || (e.has_shadow && e.shadow && e.shadow_available);
    const sub = [
      e.source === 'builtin' ? 'built in' : (e.has_app ? 'app' : 'add-on'),
      e.requires && !e.shadow_available ? `needs ${esc(e.requires)}` : '',
      over ? `over the ${max}-tab limit` : '',
      clash ? `<span class="tabs-clash">${clash}</span>` : '',
    ].filter(Boolean).join(' · ');
    const sw = (kind, has, on, label = kind) => has
      ? `<label class="tabs-sw"><input type="checkbox" data-i="${i}" data-k="${kind}"` +
        `${on ? ' checked' : ''}>${label}</label>`
      : `<label class="tabs-sw na">${label} —</label>`;
    return `<div class="tabs-row${over ? ' overflow' : ''}">
      <button class="tabs-move" onclick="moveUITab(${i},-1)" ${i === 0 ? 'disabled' : ''}>↑</button>
      <button class="tabs-move" onclick="moveUITab(${i},1)" ${i === UITABS.entries.length - 1 ? 'disabled' : ''}>↓</button>
      <span class="tabs-name">${esc(e.label || e.id)}<br><span class="tabs-sub">${sub}</span></span>
      ${sw('shadow', e.has_shadow, e.shadow)}
      ${sw('web', e.has_web, e.web)}
      ${sw('star', inHome, e.star)}
      ${inHome
        ? `<label class="tabs-sw"><input type="radio" name="tabs-super" data-i="${i}" data-k="super"` +
          `${e.super ? ' checked' : ''}>superstar</label>`
        : '<label class="tabs-sw na">superstar —</label>'}
      ${e.has_device_view
        ? sw('device_view', true, e.device_view, 'device view')
          .replace('<label class="tabs-sw">', '<label class="tabs-sw" title="Show this app instead of ' +
            'Push\'s device view while one of its devices is selected">')
        : ''}
    </div>`;
  }).join('');
  $('tabs-list').querySelectorAll('input[type=checkbox]').forEach(cb => {
    cb.onchange = () => {
      const e = UITABS.entries[+cb.dataset.i];
      e[cb.dataset.k] = cb.checked;
      if (cb.dataset.k === 'star' && !cb.checked) e.super = false; // a superstar is starred
      uiTabsDirty = true;
      renderUITabs();
    };
  });
  // One superstar: choosing one clears the others, and stars it. Clicking
  // the chosen one again clears it.
  $('tabs-list').querySelectorAll('input[type=radio]').forEach(rb => {
    rb.onclick = () => {
      const i = +rb.dataset.i, was = UITABS.entries[i].super;
      UITABS.entries.forEach((e, k) => { e.super = k === i && !was; });
      if (!was) UITABS.entries[i].star = true;
      uiTabsDirty = true;
      renderUITabs();
    };
  });
}

// Menu-bar hook: an installed hack that declares web_ui + port in its own
// hack.json gets a header link, Push Hack Catalog included — no per-hack code
// here — unless its Web switch is off. Only rebuilt when the set actually
// changes, so the 10s poll doesn't kill a hover or a mid-click.
let hackLinksKey = '';
function renderHackLinks() {
  // One link per port. Two entries on the same port would be two links to
  // the same server, and only one of them can be right — the earlier one in
  // the user's own order wins, which is a rule they can change.
  const seen = new Set();
  const links = (UITABS.entries || []).filter(e => {
    if (!e.has_web || !e.web || !e.port || seen.has(e.port)) return false;
    seen.add(e.port);
    return true;
  });
  const key = links.map(e => `${e.port}${e.web_path}${e.web_label}`).join('|');
  if (key === hackLinksKey) return;
  hackLinksKey = key;
  $('hack-links').innerHTML = links.map(e =>
    `<a class="header-link" target="_blank" rel="noopener" ` +
    `href="//${location.hostname}:${e.port}${esc(e.web_path || '/')}">` +
    `${esc(e.web_label || e.label || e.id)}</a>`
  ).join('');
}

// ── Plugins ────────────────────────────────────────────────────────────────
// One GET says all: rows, job, restart. Page draws it, keeps no truth of its own.
const PLUG = {
  shown: false,      // view open
  data: null,        // last good answer
  readonly: false,
  lost: 0,           // time of first failed GET, 0 = fine
  acting: false,     // our own POST on its way
  upload: null,      // AbortController while files go up
  settle: 0,         // after restart: ask until then, Live still reads its plugins
  busy: '',          // 'job' or 'live' at last draw
  failed: '',        // why our upload did not work, until it is said
  asking: false,     // a button's question or its POST is open: one at a time
  visit: 0,          // +1 when the view closes: what began before it ends
  seq: 0, timer: null,
  open: new Set(),   // row ids
  els: new Map(),    // row id -> element
};
const PLUG_AGAIN = 'Add the files again when it is done.';
const PLUG_ADD_AGAIN = 'Add the files again.';
const PLUG_LOST = 'Push does not answer. Check that it is on and in the same network.';
const plugNum = n => n.toLocaleString('en');
const plugCount = n => plugNum(n) + (n === 1 ? ' preset' : ' presets');

// 1 MB = 1,000,000 bytes, like download pages say it
function plugMB(b) {
  if (b >= 1e9) return (b/1e9).toFixed(1) + ' GB';
  if (b >= 1e7 || !b) return Math.round(b/1e6) + ' MB';
  return (b/1e6).toFixed(1) + ' MB';
}

function showPlugins() {
  history.pushState({view:'plugins'}, '');
  show('plugins');
  $('btn-back').className = 'visible';
  $('header-sep').style.display = 'none';
  $('header-nav').style.display = 'none';
}
function startPlugins() {
  PLUG.shown = true;
  plugRender();
  plugLoad();
  api('GET', '/api/status').then(s => { PLUG.readonly = !!s.read_only; plugRender(); }, () => {});
}
function stopPlugins() {
  PLUG.shown = false;
  PLUG.visit++;
  clearTimeout(PLUG.timer);
  PLUG.seq++; // answer on its way: drop it
  for (const id of ['plug-ask', 'plug-wine-ask', 'plug-pick', 'win-pick', 'win-pin']) if ($(id).open) $(id).close('');
}

// Gives the fresh answer, null = none. hidden: ask also when the tab is hidden.
async function plugLoad(hidden = false) {
  clearTimeout(PLUG.timer);
  if (!PLUG.shown || document.hidden && !hidden) return null;
  const seq = ++PLUG.seq;
  let data = null;
  winPlugins();
  try {
    const res = await fetch('/api/plugins', {signal: AbortSignal.timeout(8000)});
    if (res.ok) data = await res.json();
  } catch (e) { /* data stays null */ }
  if (seq !== PLUG.seq) return data; // a newer one draws
  if (data) {
    // plugins come in with Add: a recipe alone is no row. What is here keeps its row
    data.rows = data.rows.filter(r => !r.recipe || r.installed || r.managed || r.packs.length);
    // Live starts, then reads its plugins: restart_needed ends a bit later
    if (PLUG.data && PLUG.data.restarting && !data.restarting) PLUG.settle = Date.now() + 60000;
    // something new waits for a restart: offer it at once
    if (!data.restart_needed || data.job.running || data.restarting
        || data.rows.some(r => r.phase === 'removing' || r.phase === 'staged') || (data.windows || {}).waits || (data.windows || {}).settings) PLUG.settle = 0;
    PLUG.data = data;
    PLUG.lost = 0;
  } else {
    PLUG.lost = PLUG.lost || Date.now();
  }
  if (PLUG.settle && Date.now() > PLUG.settle) PLUG.settle = 0;
  plugRender();
  const d = PLUG.data;
  if (PLUG.upload || PLUG.settle || d && (d.job.running || d.restarting)) PLUG.timer = setTimeout(() => plugLoad(), 1000);
  return data;
}

// Fresh state before something big. null = not now, and the user knows why.
// Add goes on in a hidden tab: the user gave the files, then looked away.
const PLUG_THEN = 'Restart Live when it is done.'; // an installer that waits for the user gives way
async function plugFresh(then) {
  const add = then === PLUG_AGAIN, visit = PLUG.visit, d = await plugLoad(add);
  if (visit !== PLUG.visit || document.hidden && !add || PLUG.readonly) return null;
  if (!d) plugFail(PLUG_LOST);
  else if (d.restarting) plugFail('Live is restarting.' + (add ? ' ' + then : ''), 'info');
  else if (d.job.running && !(d.job.setup && then === PLUG_THEN)) plugFail('Another job is running. ' + then, 'info');
  else return d;
  return null;
}

// a restart waits for this answer
const PLUG_ASKS = 'Look at your Push: Live asks if it should save your Set.';

// all buttons off?
function plugOff() {
  const d = PLUG.data;
  return !d || PLUG.readonly || PLUG.acting || !!PLUG.lost || d.job.running || d.restarting;
}

// ── Plugins: draw ──
function plugText(id, text) { if ($(id).textContent !== text) $(id).textContent = text; }

function plugSay(text) { plugText('plug-say', text); }

function plugRender() {
  if (!PLUG.shown) return;
  const d = PLUG.data, focus = document.activeElement;
  const mine = !!focus && $('view-plugins').contains(focus);
  const at = mine && focus.closest('.plug-row'), key = mine && focus.dataset.k;
  const restarting = !!d && d.restarting;
  let job = d ? d.job : {running: false, notes: [], error: ''};
  if (PLUG.upload && !job.running) job = {running: true, step: 'Uploading', done: 0, total: 0, notes: [], error: ''};

  // restart
  $('plug-bar').hidden = !d || !(restarting || d.restart_needed);
  $('plug-restart').hidden = restarting || !!PLUG.settle;
  plugText('plug-bar-msg', restarting && d.asks ? PLUG_ASKS : restarting ? 'Live is restarting...'
    : PLUG.settle ? 'Live is starting. It looks for new plugins.'
    : 'Live needs a restart.' + ((d && d.windows || {}).settings ? ' Then it also gets what a Windows plugin stored in its window, like a serial number.' : ''));

  // trouble. While Live restarts, a missing answer is normal for a while
  const lost = PLUG.lost && !((restarting || PLUG.settle) && Date.now() - PLUG.lost < 60000);
  const asking = !!d && (job.running || restarting);
  const err = lost ? (asking ? 'Push does not answer. Trying again...' : PLUG_LOST) : d ? d.error : '';
  $('plug-err').hidden = !err;
  $('plug-again').hidden = asking || !lost && !!d && d.rows.length > 0;
  plugText('plug-err-msg', err);

  // job, or what the last one said
  const stopped = job.error.startsWith('The job was stopped.'); // user did it: no error
  $('plug-job').hidden = !(job.running || job.notes.length || job.error);
  $('plug-run').hidden = !job.running;
  if (job.running) {
    const known = job.total > 0, pct = known ? Math.min(100, Math.round(job.done / job.total * 100)) : 0;
    const bar = $('plug-prog');
    plugText('plug-step', job.stopping ? 'Stopping...' : job.step);
    plugText('plug-far', known && !job.stopping ? plugMB(Math.min(job.done, job.total)) + ' of ' + plugMB(job.total) : '');
    bar.classList.toggle('any', !known);
    bar.firstElementChild.style.width = known ? pct + '%' : '';
    if (known) bar.setAttribute('aria-valuenow', pct); else bar.removeAttribute('aria-valuenow');
    bar.hidden = !!job.setup;
    $('plug-setup').hidden = $('plug-setup-open').hidden = !job.setup;
    WIN.setup = job.setup || '';
  }
  const notes = job.notes.concat(stopped ? [job.error] : []).map(n => `<li>${esc(n)}</li>`).join('');
  if ($('plug-notes')._html !== notes) $('plug-notes').innerHTML = $('plug-notes')._html = notes;
  plugText('plug-job-err', stopped ? '' : job.error);

  // of an installer that did not finish
  const left = d && d.windows && d.windows.left || [];
  $('plug-left').hidden = !left.length || job.running;
  if (left.length) {
    plugText('plug-left-say', `An installer did not finish, or brought no plugin. These files of it are still on your Push (${plugMB(left.reduce((n, l) => n + l.bytes, 0))}):`);
    const biggest = [...left].sort((a, b) => b.bytes - a.bytes), more = left.length - 8;
    const list = biggest.slice(0, 8).map(l => `<li>${esc(l.name)} (${plugMB(l.bytes)})</li>`).join('') + (more > 0 ? `<li>and ${more} more</li>` : '');
    if ($('plug-left-list')._html !== list) $('plug-left-list').innerHTML = $('plug-left-list')._html = list;
  }

  // plain lines
  plugText('plug-info', [
    PLUG.readonly ? 'Push Manager is in read-only mode, so nothing can be changed here.' : '',
    !d ? (err ? '' : 'Loading...') : !d.rows.length && !err ? 'There are no plugins yet. Add one with the button above.' : '',
    d && d.scan === 'off' && !restarting ? plugScanOff(d) : '',
  ].filter(Boolean).join(' '));
  $('plug-info').hidden = !$('plug-info').textContent;

  plugRenderRows(d ? d.rows : []);
  plugRenderWine(d && d.windows);

  // aria-disabled, not disabled: focus stays where it is
  const off = plugOff();
  $('view-plugins').querySelectorAll('button[data-act]').forEach(b => {
    const act = b.dataset.act;
    b.setAttribute('aria-disabled', String(act === 'open' || act === 'again' ? false
      : act === 'restart' && job.setup ? PLUG.readonly || PLUG.acting || !!PLUG.lost
      : act === 'cancel' || act === 'setup' ? !!job.stopping || PLUG.readonly : off));
  });

  // focus was on something that is gone now
  if (mine && (!focus.isConnected || !focus.offsetParent)) {
    const row = at && at.isConnected ? at : null;
    const next = row ? row.querySelector(`[data-k="${key}"]`) || row.querySelector('.plug-open')
      : $('plug-wine').contains(focus) && $('plug-wine').querySelector('button:not([hidden])') || [$('plug-job'), $('plug-bar'), $('plug-err')].find(el => el.contains(focus) && !el.hidden) || $('plug-add');
    next.focus({preventScroll: true});
  }

  // for screen readers: each step once, no percent
  const busy = restarting || PLUG.settle ? 'live' : job.running ? 'job' : '';
  if (busy === 'live') plugSay($('plug-bar-msg').textContent);
  else if (busy === 'job') plugSay($('plug-step').textContent);
  else if (PLUG.busy === 'live') plugSay(err || job.error || 'Live runs again.');
  else if (PLUG.busy) { plugSay(job.notes.concat(job.error || PLUG.failed || []).join(' ') || 'Done.'); PLUG.failed = ''; }
  PLUG.busy = busy;
}

function plugScanOff(d) {
  if (!d.rows.some(r => r.managed && r.phase !== 'removing'))
    return 'Plugins are switched off in Live. They are switched on at the next Restart Live after an install.';
  return d.restart_needed ? 'Plugins are switched off in Live. Restart Live switches them on.'
    : 'Plugins are switched off in Live, so these do not load. Turn on Scanning under VST3 Plugins in System.';
}

// Windows plugins: Wine and yabridge on the Push. null: a part of Push Manager does not run
function plugRenderWine(w) {
  $('plug-wine').hidden = !w;
  if (!w) return;
  const size = w.bytes ? ` (${plugMB(w.bytes)})` : '';
  // old: whole, but of another version of ours. Not damaged
  plugText('plug-wine-say', w.on ? (w.ready ? "On. Add the maker's Windows download with the button above."
      : w.old ? 'Wine needs an update. Press Update.' : 'Wine is damaged.')
    : w.waits ? 'Off after you press Restart Live.'
    : w.installed ? `Off. Wine is still on Push${size}.`
    : `Off. Turn this on to use plugins made for Windows. It downloads ${plugMB(w.download)} and needs 2.6 GB on Push.`);
  $('plug-wine-on').hidden = w.on;
  $('plug-wine-repair').hidden = !w.on || w.ready;
  $('plug-wine-repair').textContent = w.old ? 'Update' : 'Repair';
  $('plug-wine-off').hidden = !w.on;
  $('plug-wine-delete').hidden = w.on || w.waits || !w.installed;
}

function plugRenderRows(rows) {
  const box = $('plug-rows'), ids = new Set(rows.map(r => r.id));
  for (const [id, el] of PLUG.els) if (!ids.has(id)) { el.remove(); PLUG.els.delete(id); }
  rows.forEach((r, i) => {
    let el = PLUG.els.get(r.id);
    if (!el) {
      el = document.createElement('div');
      el.className = 'plug-row';
      el._n = PLUG.n = (PLUG.n || 0) + 1;
      PLUG.els.set(r.id, el);
    }
    el._row = r;
    const html = plugRowHTML(r, PLUG.open.has(r.id), 'plug-more-' + el._n);
    if (el._html !== html) el.innerHTML = el._html = html; // same: leave alone, a finger may be on it
    if (box.children[i] !== el) box.insertBefore(el, box.children[i] || null);
  });
}

function plugStatus(r) {
  if (r.phase === 'removing') return 'Goes away when you press Restart Live.' + (r.recipe ? '' : ' Add its file again to keep it.');
  // taken away by the user: no nagging. A download that failed must be seen
  const some = r.missing.names.some(n => !r.missing.removed.includes(n));
  if (r.windows && r.managed) {
    const w = (PLUG.data || {}).windows;
    if (w && !w.on) return 'Off, with Windows plugins';
    if (w && !w.ready && r.phase === 'staged') return w.old ? 'Not in use, because Wine needs an update. Press Update below.'
      : 'Not in use, because Wine is damaged. Press Repair below.';
  }
  const restart = 'Restart Live to use it.' + (some ? ' Some presets are missing.' : '');
  if (r.phase === 'staged') return restart;
  if (r.managed && !r.installed) return `Its files are gone. ${r.recipe ? 'Install it again' : 'Add its file again'} or remove it.`;
  if (r.phase === 'restart') return restart;
  if (r.managed) return some ? 'Installed, some presets missing' : 'Installed';
  if (r.installed) return 'Installed, copied by hand';
  return 'Not installed. Its presets are still here.';
}

const winBtn = (bundle, i) =>
  `<button class="plug-btn" data-act="window" data-i="${i}" data-k="window${i}" aria-label="Open window ${esc(winName(bundle))}">Open window</button>`;

// The switches for the link with Live, in the open row
function winSwitches(wins) {
  if (!wins.length) return '';
  return `<div class="plug-live"><p>Edit live: the window changes the plugin in your Set. Turn it off if a plugin makes trouble.</p>
    ${wins.map((w, i) => {
    const on = !!(WIN.links[w] || {}).on, name = esc(winName(w));
    return `<button class="plug-btn plug-switch" role="switch" aria-checked="${on}" data-act="link" data-i="${i}" data-k="link${i}" aria-label="Edit live ${name}">${wins.length > 1 ? name + ': ' : ''}${on ? 'On' : 'Off'}</button>`;
  }).join('')}</div>`;
}

// For Windows plugins: sleep while silent, in the open row
function sleepSwitches(sleep) {
  const all = Object.entries(sleep || {});
  if (!all.length) return '';
  return `<div class="plug-live"><p>Sleep when silent: saves processor time while the plugin makes no sound. Turn it off if an echo or a pattern of this plugin stops.</p>
    ${all.map(([w, on], i) => {
    const name = esc(winName(w));
    return `<button class="plug-btn plug-switch" role="switch" aria-checked="${on}" data-act="sleep" data-i="${i}" data-k="sleep${i}" aria-label="Sleep when silent ${name}">${all.length > 1 ? name + ': ' : ''}${on ? 'On' : 'Off'}</button>`;
  }).join('')}</div>`;
}

function plugRowHTML(r, open, id) {
  const total = r.packs.reduce((n, p) => n + p.count, 0);
  const meta = [r.windows ? 'Windows' : '', r.kind, !r.installed && r.size ? plugMB(r.size) : '', total ? plugCount(total) : ''].filter(Boolean).join(' · ');
  const wins = WIN.plugins[r.id] || [];
  const waits = wins.map(w => WIN.links[w]).filter(l => l && l.waits);
  const status = [plugStatus(r), waits.length ? `Edit live goes ${waits[0].on ? 'on' : 'off'} when you press Restart Live` : ''].filter(Boolean).join('. ');
  const btn = (act, label, cls = '') =>
    `<button class="plug-btn ${cls}" data-act="${act}" data-k="${act}" aria-label="${label} ${esc(r.name)}">${label}</button>`;
  const btns = r.phase === 'removing' ? (r.recipe ? btn('keep', 'Keep it') : '')
    : (r.recipe && r.managed && !r.installed ? btn('install', 'Install', 'go') : '')
    + (r.recipe && r.installed && !r.managed ? btn('manage', 'Manage') : '')
    + (wins.length === 1 ? winBtn(wins[0], 0) : '')
    + (r.managed ? btn('remove', 'Remove') : '');
  // more than one plugin in the row: each has its own line, always in sight
  const windows = r.phase === 'removing' || wins.length < 2 ? '' : `<ul class="plug-wins">${wins.map((w, i) => `<li>
      <span class="plug-pack plug-pack-name">${esc(winName(w))}</span><div class="plug-btns">${winBtn(w, i)}</div></li>`).join('')}</ul>`;
  const packs = r.packs.map((p, i) => `<li>
      <div class="plug-pack"><span class="plug-pack-name">${esc(p.name)}</span>
        <span class="plug-meta">${plugCount(p.count)}${p.same > 0 ? `, ${plugNum(p.same)} ${p.same === 1 ? 'was' : 'were'} in your library already` : ''}</span></div>
      <button class="plug-btn" data-act="pack" data-i="${i}" data-k="pack${i}" aria-label="Remove presets ${esc(p.name)}">Remove</button>
    </li>`).join('');
  const home = /^https:\/\//i.test(r.homepage)
    ? `<a href="${esc(r.homepage)}" target="_blank" rel="noopener noreferrer" data-k="home">Website</a>` : '';
  const from = !r.installed && r.hosts.length ? `Comes from ${esc(plugAnd(r.hosts))}.` : '';
  const names = r.phase === 'removing' ? [] : r.missing.names; // there it is for Keep it only
  const missing = names.length ? `<div class="plug-missing"><p>Some presets are missing: ${esc(plugAnd(names))}.</p>
      <button class="plug-btn" data-act="missing" data-k="missing" aria-label="Get presets ${esc(plugAnd(names))}">Get presets</button></div>` : '';
  return `<div class="plug-top">
      <button class="plug-open" data-act="open" data-k="open" aria-expanded="${open}" aria-controls="${id}">
        <span class="plug-arrow" aria-hidden="true">›</span>
        <span class="plug-what"><span class="plug-name">${esc(r.name)}</span>
          <span class="plug-meta">${esc(meta)}</span>
          <span class="plug-status">${esc(status)}</span></span>
      </button>
      <div class="plug-btns">${btns}</div>
    </div>
    ${windows}
    <div class="plug-more" id="${id}"${open ? '' : ' hidden'}>
      ${packs ? `<ul>${packs}</ul>` : missing ? '' : '<p>No presets added yet.</p>'}
      ${missing}
      ${r.phase === 'removing' ? '' : winSwitches(wins) + sleepSwitches(r.sleep)}
      ${from || home ? `<p>${from} ${home}</p>` : ''}
    </div>`;
}

const plugAnd = list => list.length < 2 ? list.join('') : list.slice(0, -1).join(', ') + ' and ' + list[list.length - 1];

// ── Plugins: do ──
// Dialog. Gives the value of the pressed button, '' = cancel.
function plugDialog(id) {
  const dlg = $(id);
  dlg.returnValue = '';
  dlg._at = performance.now();
  dlg.showModal();
  return new Promise(done => dlg.addEventListener('close', () => done(dlg.returnValue), {once: true}));
}
async function plugAsk(text, yes, more = '', danger = false) {
  $('plug-ask-msg').textContent = text;
  $('plug-ask-more').textContent = more;
  $('plug-ask-yes').textContent = yes;
  $('plug-ask-yes').classList.toggle('go', !danger);
  return await plugDialog('plug-ask') === 'yes';
}

function plugFail(text, type = 'error') { toast(text, type); plugSay(text); }

// POST, once: never sent again by itself. Throws an Error to show; no
// message: the page says it already. busy: 409, not an error, just not now.
async function plugPost(path, body, signal) {
  const opts = {method: 'POST', signal};
  if (body instanceof FormData) opts.body = body;
  else if (body) { opts.body = JSON.stringify(body); opts.headers = {'Content-Type': 'application/json'}; }
  let res;
  try { res = await fetch('/api/plugins/' + path, opts); }
  catch (e) { throw new Error(signal && signal.aborted ? '' : path === 'add' ? 'The upload did not arrive. ' + PLUG_ADD_AGAIN : PLUG_LOST); }
  const said = await res.text().catch(() => '');
  let out = {};
  try { out = JSON.parse(said) || {}; } catch (e) { /* no JSON */ }
  if (res.ok) return out;
  // 502 and 503 are plain text. Never show an HTML page
  const plain = /^text\/plain\b/i.test(res.headers.get('Content-Type') || '') ? said.trim() : '';
  const text = out.error || plain || 'That did not work (error ' + res.status + ').';
  if (res.status === 403 && /read-only/.test(text)) { PLUG.readonly = true; throw new Error(''); }
  const again = path !== 'add' ? '' : res.status === 409 ? ' ' + PLUG_AGAIN : res.status === 503 ? ' ' + PLUG_ADD_AGAIN : '';
  const err = new Error(text + again);
  err.busy = res.status === 409;
  err.status = res.status;
  throw err;
}
function plugFailed(e) { if (e.message) plugFail(e.message, e.busy ? 'info' : 'error'); }

// One change at a time. Gives the answer, null = did not work.
async function plugDo(path, body, signal) {
  if (PLUG.acting) return null;
  PLUG.acting = true;
  PLUG.failed = '';
  plugRender();
  try {
    const out = await plugPost(path, body, signal);
    if (path !== 'pack/remove' && path !== 'leftovers') PLUG.settle = 0; // those need no restart
    return out;
  }
  catch (e) { if (path === 'add' && !e.busy) PLUG.failed = e.message || 'The upload was cancelled.'; plugFailed(e); return null; }
  finally {
    PLUG.acting = false;
    PLUG.upload = null;
    plugRender();
    await plugLoad();
  }
}

// job box or restart bar may be off screen on a phone
function plugReveal(id) { if (!$(id).hidden) $(id).scrollIntoView({block: 'nearest'}); }

// going: rows that the restart takes away
const plugAskRestart = (going, setup) => plugAsk((setup ? `${setup} is not finished, and a restart ends it. ` : '') + 'Restart Live now? The open Set closes. If it has changes, your Push asks if you want to save them. The screen comes back after about 30 seconds.', 'Restart Live',
  going.length ? `${plugAnd(going.map(r => r.name))} ${going.length === 1 ? 'goes' : 'go'} away. Sets that use ${going.length === 1 ? 'it' : 'them'} open without ${going.length === 1 ? 'it' : 'them'}.` : '');

const plugAskWine = () => plugAsk(`This downloads Wine and yabridge (${plugMB(PLUG.data.windows.download)}) from the internet. A plugin's installer runs on your Push. Add only files from the maker's own site.`, 'Turn on',
  'A serial number or a login that you type in a plugin\'s window can be gone when the window closes.');

// A Windows plugin cannot come in while they are off. Asks to turn them on, and that is all. true: it may
async function plugWineFirst(r) {
  const w = PLUG.data.windows;
  if (!r.windows || !w || w.on) return true;
  if (await plugAsk(`${r.name} is a Windows plugin. Turn on Windows plugins first, then install it.`, 'Turn on...')) await PLUG_ACTS.wineOn();
  return false;
}

const PLUG_ACTS = {
  async setup() { await winAsk(WIN_SETUP); },
  async wineOn() {
    if (PLUG.data.windows.ready) { // only the switch
      if (await plugDo('windows', {on: true, delete: false})) plugReveal('plug-bar');
      return;
    }
    if (await plugAskWine() && await plugDo('windows', {on: true, delete: false})) plugReveal('plug-job');
  },
  async wineRepair() {
    const act = PLUG.data.windows.old ? 'Update' : 'Repair';
    if (await plugAsk(`${act} Wine? This can download it again (${plugMB(PLUG.data.windows.download)}).`, act)
        && await plugDo('windows', {on: true, delete: false})) plugReveal('plug-job');
  },
  async leftDelete() {
    if (await plugAsk('Delete these files?', 'Delete', 'If a folder belongs to a plugin that you use, its settings and presets go too.', true)
        && await plugDo('leftovers', {delete: true})) plugReveal('plug-job');
  },
  async leftKeep() { if (await plugDo('leftovers', {delete: false})) plugReveal('plug-bar'); },
  async wineOff() {
    const what = await plugDialog('plug-wine-ask');
    if (what && await plugDo('windows', {on: false, delete: what === 'delete'})) plugReveal('plug-bar');
  },
  async wineDelete() {
    if (await plugAsk('Delete Wine, all Windows plugins and the presets that came with them?', 'Delete', 'This also deletes the settings, licenses and presets that you saved in these plugins. Sets that use them open without them.', true)
        && await plugDo('windows', {on: false, delete: true})) plugReveal('plug-job');
  },
  open(r) { if (!PLUG.open.delete(r.id)) PLUG.open.add(r.id); plugRender(); },
  again() { plugLoad(); },
  async install(r) {
    if (!await plugWineFirst(r)) return;
    if (await plugAsk(`Install ${r.name}? This downloads ${plugMB(r.size)} from ${plugAnd(r.hosts)}.`, 'Install')
        && await plugDo('install', {id: r.id})) plugReveal('plug-job');
  },
  async manage(r) {
    if (await plugAsk(`Let Push Manager take over ${r.name}? Its own version replaces yours when you press Restart Live.`, 'Manage')
        && await plugDo('install', {id: r.id})) plugReveal('plug-job');
  },
  async keep(r) {
    if (!r.installed) return PLUG_ACTS.install(r); // files gone: all of it comes again
    if (!await plugWineFirst(r)) return;
    const m = r.missing;
    if (m.size > 0 && !await plugAsk(`Keep ${r.name}${m.names.length ? ' and get its missing presets' : ''}? This downloads ${plugMB(m.size)} from ${plugAnd(m.hosts)}.`, 'Keep it')) return;
    if (await plugDo('install', {id: r.id}) && m.size > 0) plugReveal('plug-job');
  },
  async missing(r) {
    if (!await plugWineFirst(r)) return;
    if (await plugAsk(`Get the missing presets? This downloads ${plugMB(r.missing.size)} from ${plugAnd(r.missing.hosts)}.`, 'Get presets')
        && await plugDo('install', {id: r.id})) plugReveal('plug-job');
  },
  async remove(r) {
    if (await plugAsk(`Remove ${r.name} and the presets that came with it? This happens when you press Restart Live. Sets that use it will open without it.`, 'Remove', '', true))
      if (await plugDo('remove', {id: r.id})) plugSay(r.name + ' goes away when you press Restart Live.');
  },
  async pack(r, btn) {
    const p = r.packs[btn.dataset.i];
    const n = p.count - p.same; // the user's own ones are never deleted
    const text = n > 1 ? `Remove these ${plugNum(n)} presets (${p.name})? Presets you changed stay.`
      : n === 1 ? `Remove this preset (${p.name})? If you changed it, it stays.`
      : `Remove ${p.name} from the list? Its presets were in your library already, so they stay.`;
    if (!await plugAsk(text, 'Remove', '', true)) return;
    const out = await plugDo('pack/remove', {plugin: p.plugin, pack: p.name});
    if (!out) return;
    const done = !out.kept ? 'Presets removed.'
      : `Presets removed. ${plugCount(out.kept)} ${out.kept === 1 ? 'stays' : 'stay'}, because you changed ${out.kept === 1 ? 'it' : 'them'}.`;
    toast(done, 'success');
    plugSay(done);
  },
  async restart() {
    // the page may be old: another browser can have removed a plugin
    for (let told = null; ;) {
      const d = await plugFresh(PLUG_THEN);
      if (!d) return;
      if (!d.restart_needed) { plugFail('Live needs no restart any more.', 'info'); return; }
      const off = !!d.windows && d.windows.waits;
      const going = d.rows.filter(r => r.phase === 'removing' || off && r.windows && r.managed && r.phase !== 'staged');
      if (told && going.every(r => told.has(r.id))) break; // answered, and nothing new to tell
      if (!await plugAskRestart(going, d.job.setup)) return;
      told = new Set(going.map(r => r.id));
    }
    if (await plugDo('restart')) plugReveal('plug-bar');
  },
  async cancel() {
    const up = PLUG.upload;
    try { await plugPost('cancel'); }
    catch (e) { plugFailed(e); }
    if (up) up.abort();
    await plugLoad();
  },
  async window(r, btn) { await winAsk((WIN.plugins[r.id] || [])[btn.dataset.i || 0]); },
  async link(r, btn) {
    const plugin = (WIN.plugins[r.id] || [])[btn.dataset.i];
    if (!plugin) return;
    const {on, is_in} = WIN.links[plugin] || {};
    if (await plugDo('link', {plugin, on: on ? '' : 'on'}))
      plugSay(!on === !!is_in ? 'No restart is needed.' : `Edit live goes ${on ? 'off' : 'on'} when you press Restart Live.`);
  },
  async sleep(r, btn) {
    const [plugin, on] = Object.entries(r.sleep || {})[btn.dataset.i] || [];
    if (!plugin || !await plugDo('sleep', {plugin, on: on ? '' : 'on'})) return;
    const text = `Sleep when silent is ${on ? 'off' : 'on'} for ${winName(plugin)}, from the next time Live loads it.`;
    toast(text, 'success');
    plugSay(text);
  },
  async forget() {
    if (await plugAsk('Forget all browsers? Each one needs a new PIN before it opens a plugin window again.', 'Forget', '', true)
        && await plugDo('window/forget', {session: WIN.id})) { toast('All browsers are forgotten.', 'success'); plugSay('All browsers are forgotten.'); }
  },
  async add() {
    const what = await plugDialog('plug-pick');
    if (what) $(what === 'folder' ? 'plug-folder' : 'plug-files').click();
  },
};

$('view-plugins').addEventListener('click', e => {
  const btn = e.target.closest('button[data-act]');
  if (!btn || btn.getAttribute('aria-disabled') === 'true') return;
  const act = btn.dataset.act, row = btn.closest('.plug-row');
  const go = () => PLUG_ACTS[act](row && row._row, btn);
  if (act === 'open' || act === 'again' || act === 'cancel') { go(); return; }
  if (PLUG.asking) return;
  PLUG.asking = true;
  go().finally(() => { PLUG.asking = false; });
});
document.querySelectorAll('.plug-dlg').forEach(dlg => dlg.addEventListener('click', e => {
  const beside = e.target === dlg;
  // second half of a double click on the button that opened it
  if (performance.now() - dlg._at < 300 && (beside || e.target.closest('.confirm'))) e.preventDefault();
  else if (beside) dlg.close('');
}));

// ── Plugins: files ──
// list: [{file, path}]. The server wants relativePath before each file.
async function plugAdd(list) {
  const now = await plugFresh(PLUG_AGAIN);
  if (!now || PLUG.acting) return; // somebody else may have started a job
  if (!list.length) { plugFail('There are no files in it.'); return; }
  if (list.length > 20000) { plugFail('Too many files: 20,000 at most.'); return; }
  // the server says no too, but a browser does not show an answer that comes while it still sends
  const size = list.reduce((n, f) => n + f.file.size, 0);
  if (now.room != null && size > now.room) {
    plugFail(`There is not enough free space on the Push: this has ${fmtBytes(size)}, and 3 GB must stay free.`);
    return;
  }
  const form = new FormData();
  for (const f of list) {
    form.append('relativePath', f.path);
    form.append('file', f.file);
  }
  PLUG.upload = new AbortController();
  const sent = plugDo('add', form, PLUG.upload.signal);
  plugLoad(); // starts the asking: the server says how far it is
  plugReveal('plug-job');
  await sent;
}

for (const id of ['plug-files', 'plug-folder']) {
  $(id).onchange = () => {
    const list = Array.from($(id).files, f => ({file: f, path: f.webkitRelativePath || f.name}));
    $(id).value = '';
    plugAdd(list);
  };
}
$('plug-pick-folder').hidden = !('webkitdirectory' in $('plug-folder'));

// Files of a dropped file or folder
async function plugWalk(entry, list) {
  if (list.length > 20000) return;
  if (entry.isFile) {
    list.push({file: await new Promise((ok, bad) => entry.file(ok, bad)), path: entry.fullPath.replace(/^\/+/, '')});
    return;
  }
  const reader = entry.createReader();
  for (;;) { // 100 at a time
    const some = await new Promise((ok, bad) => reader.readEntries(ok, bad));
    if (!some.length) return;
    for (const e of some) await plugWalk(e, list);
  }
}

// Whole window: a file dropped beside the view must not replace the page
function plugDrag(e, over) {
  if (!PLUG.shown || !e.dataTransfer || !Array.from(e.dataTransfer.types).includes('Files')) return false;
  e.preventDefault();
  $('view-plugins').classList.toggle('drag-over', over && !plugOff());
  return true;
}
window.addEventListener('dragover', e => plugDrag(e, true));
window.addEventListener('dragleave', e => { if (!e.relatedTarget) $('view-plugins').classList.remove('drag-over'); });
window.addEventListener('drop', async e => {
  if (!plugDrag(e, false) || PLUG.asking) return;
  // before any await: the items are empty after it
  const entries = [], list = [];
  for (const item of e.dataTransfer.items) {
    const entry = item.webkitGetAsEntry && item.webkitGetAsEntry(), file = item.getAsFile();
    if (entry) entries.push(entry); else if (file) list.push({file, path: file.name});
  }
  const visit = PLUG.visit;
  try { for (const x of entries) await plugWalk(x, list); }
  catch (err) { plugFail('These files cannot be read.'); return; }
  if (visit === PLUG.visit) plugAdd(list);
});

document.addEventListener('visibilitychange', () => {
  if (document.hidden) clearTimeout(PLUG.timer); else plugLoad();
});

// ── A plugin's own window ──────────────────────────────────────────────────
// It runs on Push, noVNC shows it. The server says how far it is, once a second.
const WIN = {
  plugins: {},       // row id -> bundles that have a window
  links: {},         // bundle -> {on, is_in, waits, devices}: the window can edit the one in Live
  shown: false,
  id: sessionStorage.getItem('win') || '', // secret of our window: also good after a reload
  rfb: null,
  joining: false,
  timer: null, seq: 0,
};
const WIN_SETUP = ':setup'; // in the place of a bundle: the installer that needs the user
const winName = bundle => bundle === WIN_SETUP ? WIN.setup || 'Installer' : bundle.replace(/\.vst3$/, '');

async function winPlugins() {
  try {
    const res = await fetch('/api/plugins/window', {signal: AbortSignal.timeout(8000)});
    if (!res.ok) return;
    const {plugins, links, known} = await res.json();
    WIN.known = known;
    $('win-browsers').hidden = !Object.keys(plugins).length;
    const same = JSON.stringify([plugins, links]) === JSON.stringify([WIN.plugins, WIN.links]);
    WIN.plugins = plugins;
    WIN.links = links;
    if (!same) plugRender();
  } catch (e) { /* the page says it for the list */ }
}

function winKeep(id) {
  WIN.id = id;
  if (id) sessionStorage.setItem('win', id); else sessionStorage.removeItem('win');
}

const winAskLink = bundle => plugAsk(`Edit ${winName(bundle)} live? What you change in its window then changes in your Set.`, 'Turn on',
  'Push Manager puts a small part of its own in front of this plugin when you press Restart Live. The plugin itself does not change.');

// More than one in the Set: which? '' = first or only one, null = cancel
async function winDevice(bundle) {
  const link = WIN.links[bundle], devices = link && link.is_in ? link.devices : [];
  if (devices.length < 2) return '';
  $('win-pick-list').innerHTML = devices.map((n, i) => `<button class="sh-btn confirm go" value="${n}">${i + 1}</button>`).join('');
  return await plugDialog('win-pick') || null;
}

// Room for the picture, in real pixels, and how many of them make one of the page
function winRoom() {
  const box = $('win-screen'), r = window.devicePixelRatio || 1;
  const w = box.clientWidth || innerWidth, h = box.clientHeight || innerHeight - 222; // not shown yet: about, with the yellow line
  return `${Math.floor(w * r)} ${Math.floor(h * r)} ${r}`;
}

async function winAsk(bundle) {
  if (!bundle) return;
  if (!localStorage.getItem('win-told')) {
    if (!await plugAsk('Everybody in your network can open this page, and what you type goes through the network unencrypted.', 'I understand',
      'So type passwords and serial numbers only in a network that you trust. Before a window opens, the screen of your Push shows a PIN.')) return;
    localStorage.setItem('win-told', '1');
  }
  WIN.bundle = bundle;
  WIN.device = await winDevice(bundle);
  if (WIN.device === null) return;
  await winPlugins(); // is this browser still known?
  if (WIN.known) {
    try { winShow(bundle, await winPost('')); return; }
    catch (e) { if (e.status !== 403) { plugFailed(e); return; } } // not any more: PIN
  }
  try { WIN.ask = (await plugPost('window/pin', {plugin: bundle})).ask; }
  catch (e) { plugFailed(e); return; }
  $('win-digits').value = '';
  $('win-pin-err').textContent = '';
  if (await plugDialog('win-pin') !== 'yes') { winNoPin(); return; }
  WIN.ask = '';
  winShow(bundle, WIN.fresh);
}
const winPost = async pin => (await plugPost('window/open', {plugin: WIN.bundle, pin, device: WIN.device, room: winRoom()})).session;
function winShow(bundle, session) {
  winKeep(session);
  $('win-name').textContent = winName(bundle);
  $('win-say').textContent = '';
  history.pushState({view: 'window'}, '');
  show('window');
}
// Takes the PIN off the Push. keepalive: also while the page goes away
function winNoPin() {
  if (!WIN.ask) return;
  fetch('/api/plugins/window/cancel', {method: 'POST', keepalive: true, headers: {'Content-Type': 'application/json'},
    body: JSON.stringify({ask: WIN.ask})}).catch(() => {});
  WIN.ask = '';
}
window.addEventListener('pagehide', winNoPin);
$('win-pin-no').onclick = () => $('win-pin').close('');
$('win-pin-form').addEventListener('submit', async e => {
  e.preventDefault();
  if ($('win-pin-yes').disabled) return;
  $('win-pin-yes').disabled = true;
  try {
    WIN.fresh = await winPost($('win-digits').value);
    $('win-pin').close('yes');
  } catch (err) {
    $('win-pin-err').textContent = err.message;
    $('win-digits').select();
  } finally { $('win-pin-yes').disabled = false; }
});

function startWindow() { WIN.shown = true; winLook(); }
function stopWindow() {
  WIN.shown = false;
  WIN.seq++;
  clearTimeout(WIN.timer);
  winWeb(null);
  if (WIN.rfb) WIN.rfb.disconnect(); // Push closes it when nobody comes back
}

function winSay(text) { plugText('win-say', text); }

async function winLook() {
  clearTimeout(WIN.timer);
  if (!WIN.shown) return;
  const seq = ++WIN.seq;
  let w = null, lost = false;
  try {
    const res = await fetch('/api/plugins/window', {signal: AbortSignal.timeout(8000)});
    lost = !res.ok;
    if (res.ok) {
      const all = await res.json();
      w = all.window;
      WIN.links = all.links;
    }
    if (WIN.restarts && !lost) {
      const now = await fetch('/api/plugins', {signal: AbortSignal.timeout(8000)});
      if (now.ok) WIN.restarts = (await now.json()).restarting;
    }
  } catch (e) { lost = true; }
  if (seq !== WIN.seq) return;
  if (lost) winSay(PLUG_LOST);
  else { winDraw(WIN.id ? w : null); winPage(WIN.id && w ? w.page : 0); winWeb(WIN.id && w && w.phase === 'open' ? w.web : null); }
  // a menu of the plugin can open over its web page: then the picture must come back soon
  WIN.timer = setTimeout(winLook, w && w.phase === 'open' && WIN.rfb ? WIN.web ? 500 : 2000 : 1000);
}

// A web page that the plugin wants to open: Push has no browser. Everybody can read its number, only we
// get the address. `number` 0: none
async function winPage(number) {
  if (!number) { winNoPage(); return; }
  const id = WIN.id;
  try {
    const {address, waits, port, app} = await plugPost('window/page', {session: id});
    if (id !== WIN.id || !address) { winNoPage(); return; }
    const to = new URL(address); // as the browser reads it: this host is where it goes
    if (!['http:', 'https:'].includes(to.protocol)) { winNoPage(); return; }
    plugText('win-page-host', to.host);
    $('win-page-open').href = to.href;
    if (number !== WIN.page) { WIN.page = number; $('win-answer-text').value = ''; plugText('win-answer-msg', ''); }
    $('win-page-app').hidden = !port;
    plugText('win-page-app', app ? 'The installer app is ready. Press Open page on the computer where it runs: the plugin then gets its answer by itself.'
      : 'Easier: before you press Open page, open the installer app on this computer and choose Sign in to a plugin.');
    if (waits) $('win-answer').hidden = false; // stays: it has the answer to the last one
    $('win-page').hidden = false;
  } catch (e) { if (e.status) winNoPage(); } // else Push does not answer now: the next look says more
}
function winNoPage() {
  WIN.page = 0;
  $('win-page').hidden = $('win-answer').hidden = true;
  $('win-answer-text').value = '';
  $('win-page-open').removeAttribute('href');
}
// The answer of the maker's page is for the plugin, but it came to this computer. Push gives it on
$('win-answer').addEventListener('submit', async e => {
  e.preventDefault();
  const button = $('win-answer-go'), address = $('win-answer-text').value;
  if (button.disabled || !address.trim()) return;
  button.disabled = true;
  plugText('win-answer-msg', 'The plugin gets it...');
  try {
    const {text} = await plugPost('window/answer', {session: WIN.id, address});
    $('win-answer-text').value = '';
    plugText('win-answer-msg', text);
  } catch (err) { plugText('win-answer-msg', err.message); }
  finally { button.disabled = false; }
});
$('win-page-done').onclick = () => { winNoPage(); plugPost('window/page-done', {session: WIN.id}).catch(() => {}); };

// What is missing until this window changes the Set: text, and the button for the next step
function winLinkStep(link) {
  if (WIN.restarts) return ['Live is restarting...'];
  if (!link || !link.on) return ['Edit live is off. Changes stay in this window.', 'Edit live', 'link'];
  if (!link.is_in) return ['Changes stay in this window until you restart Live.', 'Restart Live', 'restart'];
  if (!link.devices.length) return ['Not in your Set. Changes stay in this window.'];
  return ['Changes here do not reach Live yet. The plugin is in your Set.', 'Connect', 'connect'];
}

function winDraw(w) {
  const phase = w ? w.phase : 'none', open = phase === 'open';
  const setup = !!w && w.setup;
  if (setup && phase === 'ended' && !w.error || !w && WIN.isSetup) { // it is over: the Plugins page has the rest
    WIN.isSetup = false;
    winKeep('');
    history.back();
    return;
  }
  WIN.isSetup = setup;
  $('win-done').hidden = !(setup && open);
  WIN.now = w && w.plugin + '.vst3';
  $('win-link').hidden = !open || setup || w.linked !== null;
  const [text, label, act] = open ? winLinkStep(WIN.links[WIN.now]) : [''];
  plugText('win-link-msg', text);
  $('win-step').hidden = !act;
  plugText('win-step', label || '');
  $('win-step').dataset.act = act || '';
  if (w) plugText('win-name', setup ? winName(WIN_SETUP) : w.plugin);
  $('win-again').hidden = phase !== 'ended';
  $('win-give').hidden = !(open && w.linked !== null && w.manual);
  $('win-type').hidden = !open || !!w.web && w.web.state === 'open'; // the keys go into the picture
  $('win-presets').hidden = !(open && w.presets);
  const prog = $('win-prog'), known = !!w && w.total > 0;
  prog.hidden = phase !== 'starts';
  prog.classList.toggle('any', !known);
  prog.firstElementChild.style.width = known ? Math.min(100, w.done / w.total * 100) + '%' : '';
  if (known) prog.setAttribute('aria-valuenow', Math.round(w.done / w.total * 100)); else prog.removeAttribute('aria-valuenow');
  if (phase === 'none') winSay('This window is closed. Open it from the Plugins page.');
  else if (phase === 'starts') winSay(w.step + '...');
  else if (phase === 'ended') winSay(w.error || 'The window was closed.');
  else {
    winSay(setup ? 'It opens in a few seconds. Click through it. If it does not end by itself, press Done.' : w.linked !== null ? 'Connected with the plugin in your Set: what you change here changes there.' : '');
    if (!WIN.rfb && !WIN.joining) winJoin();
  }
}

// One point of the plugin = 1, 2, 3... real pixels of the page. Anything else is blurry. Only a
// plugin that is too large gets smaller.
function winScale(rfb) {
  const box = $('win-screen'), r = window.devicePixelRatio || 1, d = rfb._display, canvas = rfb._canvas;
  if (!d.width || !d.height || !box.clientWidth) return;
  const most = Math.min(box.clientWidth * r / d.width, box.clientHeight * r / d.height);
  const n = most < 1 ? most : Math.floor(most);
  d.scale = n / r;
  canvas.style.imageRendering = n > 1 ? 'pixelated' : '';
  // in the middle, but not between two pixels
  canvas.style.transform = '';
  const at = canvas.getBoundingClientRect(), off = x => (Math.round(x * r) - x * r) / r;
  canvas.style.transform = `translate(${off(at.left)}px, ${off(at.top)}px)`;
  winWebPlace();
}

// Some plugins draw their window as a web page. Push cannot, so this browser does it, over the place where
// the page is in the picture. It has another port, so another origin: it can do nothing with our page.
function winWeb(web) {
  $('win-cannot').hidden = !(web && web.state === 'cannot');
  if (!web || web.state === 'cannot' || !WIN.rfb) {
    if (WIN.frame) WIN.frame.remove();
    WIN.frame = WIN.web = null;
    return;
  }
  const old = WIN.web;
  WIN.web = web;
  if (!WIN.frame) {
    const f = WIN.frame = document.createElement('iframe');
    f.title = 'Window of the plugin';
    f.referrerPolicy = 'no-referrer';
    f.sandbox = 'allow-scripts allow-same-origin allow-forms allow-modals allow-popups allow-popups-to-escape-sandbox allow-downloads allow-pointer-lock';
    f.allow = 'clipboard-read; clipboard-write; fullscreen';
    $('win-screen').append(f);
  }
  winWebPlace();
  if (!old || old.number !== web.number && !WIN.frame.dataset.runs) winWebOpen(WIN.frame);
}
async function winWebOpen(frame) {
  try {
    const {port, token} = await plugPost('window/web', {session: WIN.id});
    if (WIN.frame === frame) frame.src = `http://${location.hostname}:${port}/__push/enter?${token}`;
  } catch (e) { if (WIN.frame === frame) winWeb(null); } // the next look tries again
}
function winWebPlace() {
  const {web, frame, rfb} = WIN;
  if (!web || !frame || !rfb) return;
  const box = $('win-screen').getBoundingClientRect(), at = rfb._canvas.getBoundingClientRect(), n = rfb._display.scale;
  frame.style.width = web.width / web.scale + 'px';
  frame.style.height = web.height / web.scale + 'px';
  frame.style.transform = `translate(${at.left - box.left + web.x * n}px, ${at.top - box.top + web.y * n}px) scale(${n * web.scale})`;
  frame.style.visibility = web.state === 'covered' ? 'hidden' : '';
}
window.addEventListener('message', e => {
  if (!WIN.frame || e.source !== WIN.frame.contentWindow || e.data !== 'push-view-used') return;
  WIN.frame.dataset.runs = '1'; // from now on the plugin itself tells it where to go
  // Push closes a window without input, and it sees only the picture
  const {rfb} = WIN;
  if (rfb && rfb._rfbConnectionState === 'connected') rfb.constructor.messages.pointerEvent(rfb._sock, rfb._display.width - 1, rfb._display.height - 1, 0);
});

// Without a quality, Xvnc sends no JPEG. noVNC has no setting for that
function winLossless(RFB) {
  const m = RFB.messages;
  if (m.asWas) return;
  m.asWas = m.clientEncodings;
  m.clientEncodings = (sock, all) => m.asWas(sock, all.filter(n => n < -32 || n > -23));
}

new ResizeObserver(() => {
  clearTimeout(WIN.sizes);
  if (WIN.rfb) winScale(WIN.rfb);
  WIN.sizes = setTimeout(() => {
    if (WIN.shown && WIN.id && WIN.rfb) plugPost('window/size', {session: WIN.id, room: winRoom()}).catch(() => {});
  }, 300);
}).observe($('win-screen'));

async function winJoin() {
  WIN.joining = true;
  try {
    const {default: RFB} = await import('/novnc/core/rfb.js');
    const {token} = await plugPost('window/token', {session: WIN.id});
    if (!WIN.shown) return;
    const to = `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/plugins/window/ws?token=${token}`;
    winLossless(RFB);
    const rfb = WIN.rfb = new RFB($('win-screen'), to, {shared: true});
    rfb._updateScale = () => winScale(rfb); // it calls this when the picture or the page has another size
    rfb.background = 'transparent';
    rfb.addEventListener('connect', () => {
      rfb.focus();
      plugPost('window/size', {session: WIN.id, room: winRoom()}).catch(() => {});
    });
    rfb.addEventListener('disconnect', () => {
      if (WIN.rfb === rfb) WIN.rfb = null;
      WIN.timer = setTimeout(winLook, 500); // it says why
    });
  } catch (e) {
    if (/belongs to another page/.test(e.message)) winKeep('');
    else if (!e.busy) plugFailed(e);
  } finally { WIN.joining = false; }
}

async function winOpen(device) {
  try { await plugPost('window/again', {session: WIN.id, device}); }
  catch (e) { plugFailed(e); }
  winLook();
}
$('win-again').onclick = () => winOpen('');
const WIN_STEPS = {
  async link(plugin) { if (await winAskLink(plugin)) await plugPost('link', {plugin, on: 'on'}); },
  async restart() {
    const res = await fetch('/api/plugins', {signal: AbortSignal.timeout(8000)});
    if (!res.ok) throw new Error(PLUG_LOST);
    const d = await res.json();
    if (d.job.running && !d.job.setup) throw new Error('Another job is running. Restart Live when it is done.');
    if (!d.restarting) {
      if (!await plugAskRestart(d.rows.filter(r => r.phase === 'removing'))) return;
      await plugPost('restart');
    }
    WIN.restarts = true;
  },
  async connect(plugin) {
    const device = await winDevice(plugin);
    if (device !== null) await winOpen(device);
  },
};
$('win-step').onclick = async () => {
  const act = WIN_STEPS[$('win-step').dataset.act];
  if (!act || WIN.steps) return;
  WIN.steps = true;
  try { await act(WIN.now); }
  catch (e) { plugFailed(e); }
  finally { WIN.steps = false; }
  winLook();
};
$('win-give').onclick = async () => {
  try { await plugPost('window/send', {session: WIN.id}); toast('Sent to Live.', 'success'); }
  catch (e) { plugFailed(e); }
};
// The plugin's presets in the User Library. The server knows the files, we only their numbers
const WIN_ROWS = 200;
function winFind() {
  const words = $('win-find').value.toLowerCase().split(/\s+/).filter(Boolean);
  const all = WIN.presets.filter(p => words.every(w => p.text.includes(w)));
  $('win-found').replaceChildren(...all.slice(0, WIN_ROWS).map(p => {
    const row = document.createElement('button'), folder = document.createElement('small');
    row.value = p.number;
    folder.textContent = p.folder;
    row.append(p.name, folder);
    return row;
  }));
  plugText('win-found-msg', !WIN.presets.length ? 'Your User Library has no presets for this plugin.' : !all.length ? 'No preset with this name.'
    : all.length > WIN_ROWS ? `${WIN_ROWS} of ${all.length}. Search to see the others.` : '');
}
$('win-find').addEventListener('input', winFind);
$('win-find').addEventListener('keydown', e => { if (e.key === 'Enter') e.preventDefault(); }); // else it closes
$('win-presets').onclick = async () => {
  const button = $('win-presets');
  let back = button;
  button.disabled = true;
  try {
    const {presets} = await plugPost('window/presets', {session: WIN.id});
    WIN.presets = presets.map((p, number) => ({...p, number, text: `${p.folder} ${p.name}`.toLowerCase()}));
    winFind();
    const picked = plugDialog('win-list');
    $('win-find').select(); // the last search stays, typing replaces it
    const number = await picked;
    if (number === '') return;
    back = WIN.rfb || button;
    await plugPost('window/preset', {session: WIN.id, number});
    toast(`${WIN.presets[number].name} loaded.`, 'success');
  } catch (e) { plugFailed(e); }
  finally { button.disabled = false; back.focus(); }
};
$('win-done').onclick = async () => {
  try { await plugPost('window/done', {session: WIN.id}); winSay('Ending the installer...'); }
  catch (e) { plugFailed(e); }
};
$('win-close').onclick = async () => {
  if (WIN.isSetup) { WIN.isSetup = false; history.back(); return; } // the installer goes on: Cancel is on the Plugins page
  const id = WIN.id;
  winKeep('');
  if (id) plugPost('window/close', {session: id}).catch(() => {}); // it ends by itself too
  for (const t of [1000, 3000, 8000]) setTimeout(() => plugLoad(), t); // then the Plugins page knows if Live needs a restart
  history.back();
};
$('win-type').addEventListener('submit', e => {
  e.preventDefault();
  if (!WIN.rfb) return;
  for (const c of $('win-text').value) {
    const p = c.codePointAt(0);
    WIN.rfb.sendKey(p < 256 ? p : 0x1000000 | p, null); // X11's number for it
  }
  $('win-text').value = '';
});
$('win-enter').onclick = () => { if (WIN.rfb) WIN.rfb.sendKey(0xff0d, 'Enter'); };
$('win-del').onclick = () => { if (WIN.rfb) WIN.rfb.sendKey(0xff08, 'Backspace'); };

// ── Boot ───────────────────────────────────────────────────────────────────
history.replaceState({view:'home'}, '');
loadRoots(false);
refreshOptionalFeatures();
setInterval(refreshOptionalFeatures, 10000);

// While somebody looks at this page, Push's Wi-Fi does not sleep (45 s after each call).
function pageOpen() { if (!document.hidden) fetch('/api/page/open').catch(() => {}); }
pageOpen();
setInterval(pageOpen, 20000);
document.addEventListener('visibilitychange', pageOpen);

// Stop all streaming when tab hides or page unloads — prevents orphaned
// streams that keep mode=2 locked and fight against "Off" mode changes.
document.addEventListener('visibilitychange', () => {
  if (document.hidden) { stopVideoStream(); stopDrawStream(); stopMirror(); }
  else if (_mirrorTab && $('view-display').style.display !== 'none') startMirror();
});
window.addEventListener('pagehide', () => { stopVideoStream(); stopDrawStream(); stopMirror(); });


// ── PushHack Remote Script ─────────────────────────────────────────────────
let _scr = null;

async function loadScript() {
  try { _scr = await api('GET', '/api/live/script'); } catch (e) { return; }
  renderScript();
}

function renderScript() {
  const s = _scr;
  if (!s) return;
  $('scr-installed').textContent = s.installed ? 'yes' + (s.installed_version ? ' (' + s.installed_version + ')' : '') : 'no';
  $('scr-running').textContent = s.running ? 'yes (' + s.running_version + ')' : 'no';
  const msg = $('scr-msg');
  msg.classList.remove('err');
  if (!s.installed) msg.textContent = 'PushHack is not installed. Run install.sh, or install a {{NAME}} release that includes it.';
  else if (s.needs_restart && s.running) msg.textContent = 'A newer PushHack is installed. Restart Live to load it.';
  else if (!s.running) msg.textContent = 'In Live, choose PushHack in a control-surface slot (Preferences, Link/Tempo/MIDI; Input and Output: None), then restart Live.';
  else msg.textContent = 'PushHack is running.';
  const box = $('scr-old'), list = $('scr-old-list');
  box.style.display = s.old_scripts.length ? '' : 'none';
  list.textContent = '';
  for (const name of s.old_scripts) {
    const row = document.createElement('div');
    row.className = 'upd-row';
    const label = document.createElement('span');
    label.textContent = name;
    const btn = document.createElement('button');
    btn.className = 'upd-btn';
    btn.textContent = 'Remove';
    btn.disabled = !s.installed;
    btn.onclick = () => removeOldScript(name);
    row.append(label, btn);
    list.appendChild(row);
  }
}

async function removeOldScript(name) {
  if (!confirm('Remove ' + name + ' from the User Library?\n\nOnly do this when PushHack is selected in Live and no add-on needs ' + name + ' any more. Live keeps it until you restart Live.')) return;
  try {
    _scr = await api('POST', '/api/live/script/remove-old', {name: name});
    renderScript();
    toast('Removed ' + name + '. Clear its slot in Live and restart Live.', 'success');
  } catch (e) { toast('Could not remove: ' + e.message, 'error'); }
}

// ── Push Hack update ───────────────────────────────────────────────────────
let _upd = null;

async function loadUpdate() {
  try { _upd = await api('GET', '/api/update/status'); } catch (e) { return; }
  renderUpdate();
}

function updFmt(t) { return t ? new Date(t).toLocaleString() : 'never'; }

function renderUpdate() {
  const u = _upd;
  if (!u) return;
  const bar = $('update-bar');
  const show = !!u.visible && !!u.latest;
  bar.style.display = show ? '' : 'none';
  document.body.classList.toggle('has-update-bar', show);
  if (show) $('update-bar-msg').textContent = '{{NAME}} ' + u.latest.version + ' is available (you have ' + u.installed + ')' + (u.needs_installer ? '. ' + u.refused + '.' : '');

  const busy = !!u.apply && u.apply.phase !== '' && u.apply.phase !== 'failed';
  $('upd-bar-install').style.display = (u.available && !busy) ? '' : 'none';
  $('upd-install').style.display = (u.available && !busy) ? '' : 'none';
  $('upd-check').disabled = busy;
  // no update address: the reason, in place of the button and the switches
  for (const el of document.querySelectorAll('#update-card .upd-net')) el.style.display = u.disabled ? 'none' : '';
  if (busy) {
    $('update-bar-msg').textContent = 'Updating {{NAME}} to ' + u.apply.version + ': ' + u.apply.phase + '...';
    bar.style.display = '';
    document.body.classList.add('has-update-bar');
    watchUpdate(u.installed);
  }
  const res = $('upd-result');
  if (u.result) {
    res.style.display = '';
    res.className = 'upd-msg ' + (u.result.ok ? 'ok' : 'err');
    $('upd-result-txt').textContent = u.result.ok
      ? 'Updated to ' + u.result.version + '.'
      : 'Update to ' + u.result.version + ' failed and was rolled back: ' + u.result.error;
  } else res.style.display = 'none';

  $('upd-installed').textContent = u.installed;
  $('upd-latest').textContent = u.latest ? u.latest.version + (u.latest.prerelease ? ' (pre-release)' : '') : 'unknown';
  $('upd-last').textContent = updFmt(u.last_check);
  const msg = $('upd-msg');
  msg.classList.toggle('err', (!!u.last_error || !!u.refused) && !u.available);
  if (busy) msg.textContent = 'Updating: ' + u.apply.phase + '...';
  else if (u.apply && u.apply.phase === 'failed') { msg.textContent = 'Update failed: ' + u.apply.error; msg.classList.add('err'); }
  else if (u.disabled) msg.textContent = u.disabled + '.';
  else if (u.last_error) msg.textContent = 'Last check failed: ' + u.last_error + (u.available || u.needs_installer ? '. Showing the last known release.' : '');
  else if (u.available) msg.textContent = 'An update is available.';
  else if (u.needs_installer) msg.textContent = u.refused + ': run install.sh there.';
  else if (u.refused) msg.textContent = u.refused.replace(/\.?$/, '.');
  else if (u.latest) msg.textContent = 'You are up to date.';
  else msg.textContent = u.last_check ? 'No release found.' : 'Not checked yet.';
  const notes = $('upd-notes');
  const ok = u.latest && /^https:\/\/github\.com\//.test(u.latest.url || '');
  notes.style.display = ok ? '' : 'none';
  if (ok) notes.href = u.latest.url;
  $('upd-auto').checked = !!u.auto_check;
  $('upd-pre').checked = !!u.include_prerelease;
}

async function checkUpdateNow() {
  const b = $('upd-check');
  b.disabled = true;
  try {
    _upd = await api('POST', '/api/update/check');
    renderUpdate();
  } catch (e) {
    toast(/less than a minute/.test(e.message) ? 'Checked a moment ago. Try again in a minute.' : 'Check failed: ' + e.message, 'error');
  }
  b.disabled = false;
}

async function dismissUpdate() {
  if (!_upd || !_upd.latest) return;
  try {
    _upd = await api('POST', '/api/update/dismiss', {version: _upd.latest.version});
    renderUpdate();
  } catch (e) { toast('Could not dismiss: ' + e.message, 'error'); }
}

async function updateSettingsChanged() {
  try {
    _upd = await api('POST', '/api/update/settings', {
      auto_check: $('upd-auto').checked,
      include_prerelease: $('upd-pre').checked,
    });
    renderUpdate();
  } catch (e) { toast('Could not save: ' + e.message, 'error'); loadUpdate(); }
}

async function installUpdate() {
  if (!_upd || !_upd.latest) return;
  const v = _upd.latest.version;
  if (!confirm('Install {{NAME}} ' + v + ' now?\n\nApps that hold the Push screen go back to Live, and the screen goes dark for a moment. Live and audio keep running.')) return;
  try {
    _upd = await api('POST', '/api/update/apply', {version: v});
    renderUpdate();
  } catch (e) { toast('Update not started: ' + e.message, 'error'); }
}

// While an update runs, push-manager restarts, so requests fail for a moment.
// Keep asking until it answers with a new version, a result, or a failure.
let _updWatch = null;
function watchUpdate(from) {
  if (_updWatch) return;
  const t0 = Date.now();
  _updWatch = setInterval(async () => {
    let u = null;
    try { u = await api('GET', '/api/update/status'); } catch (e) {}
    if (u) {
      _upd = u;
      if (u.installed !== from) { clearInterval(_updWatch); _updWatch = null; toast('Updated to ' + u.installed, 'success'); setTimeout(() => location.reload(), 1200); return; }
      if (u.result && !u.result.ok) { clearInterval(_updWatch); _updWatch = null; renderUpdate(); return; }
      if (u.apply && u.apply.phase === 'failed') { clearInterval(_updWatch); _updWatch = null; renderUpdate(); return; }
      renderUpdate();
    }
    if (Date.now() - t0 > 180000) { clearInterval(_updWatch); _updWatch = null; toast('No answer from Push Manager after 3 minutes', 'error'); }
  }, 1000);
}

async function ackUpdateResult() {
  try { _upd = await api('POST', '/api/update/ack'); renderUpdate(); } catch (e) {}
}

loadUpdate();
loadScript();
setInterval(loadUpdate, 5 * 60 * 1000);


// ── VST3 scanning ──────────────────────────────────────────────────────────
let _vst3 = null;
let _vst3Restarting = false;

async function loadVst3() {
  if (_vst3Restarting) return;
  try { _vst3 = await api('GET', '/api/vst3'); } catch (e) { return; }
  renderVst3();
}

function renderVst3() {
  const s = _vst3;
  if (!s) return;
  const btn = $('vst3-btn'), msg = $('vst3-msg');
  msg.classList.remove('err');
  $('vst3-count').textContent = String(s.plugins);
  if (s.state === 'unknown') {
    $('vst3-state').textContent = 'unknown';
    btn.textContent = 'Not available';
    btn.disabled = true;
    msg.classList.add('err');
    msg.textContent = s.error || 'Cannot read the Live preferences.';
    return;
  }
  const on = s.state === 'on';
  $('vst3-state').textContent = on ? 'on' : 'off';
  btn.textContent = on ? 'Turn off' : 'Turn on';
  btn.disabled = !!s.busy;
  if (s.error && !s.busy) { // what the last restart could not do
    msg.classList.add('err');
    msg.textContent = s.error;
    return;
  }
  msg.textContent = s.busy ? (s.asks ? PLUG_ASKS : 'Restarting Live...')
    : on ? 'Live scans /data/.vst3 at start.'
         : 'Live does not scan for VST3 plugins.';
}

async function vst3Toggle() {
  if (!_vst3 || _vst3.state === 'unknown') return;
  const want = _vst3.state !== 'on';
  const what = want ? 'on' : 'off';
  let text = 'Turn VST3 scanning ' + what + '?\n\nLive restarts to apply this. If your Set has changes, your Push asks if you want to save them. The screen and MIDI come back after about 30 seconds.';
  if (!want) text += '\n\nPresets for VST3 plugins stop loading until you turn scanning on again.';
  if (!confirm(text)) return;
  const btn = $('vst3-btn'), msg = $('vst3-msg');
  btn.disabled = true;
  try {
    const r = await api('POST', '/api/vst3', JSON.stringify({enabled: want}));
    if (!r.restarting) { await loadVst3(); return; }
  } catch (e) {
    toast('Failed: ' + esc(e.message), 'error');
    await loadVst3();
    return;
  }
  _vst3Restarting = true;
  msg.textContent = 'Restarting Live...';
  const until = Date.now() + 12 * 60000; // an old Live that does not end takes minutes
  while (Date.now() < until) {
    await new Promise(r => setTimeout(r, 2000));
    try {
      _vst3 = await api('GET', '/api/vst3'); // busy since the answer above
      msg.textContent = _vst3.asks ? PLUG_ASKS : 'Restarting Live...';
      if (!_vst3.busy) break;
    } catch (e) { /* push-manager may be busy */ }
  }
  _vst3Restarting = false;
  renderVst3();
  if (_vst3.busy) toast('Live is still restarting', 'error');
  else if (_vst3.error || _vst3.state !== what) toast(_vst3.error || 'VST3 scanning is still ' + _vst3.state, 'error');
  else toast('VST3 scanning is ' + what, 'success');
}

// ── Plugin racks (Push's own browser) ──────────────────────────────────────
let _pr = null;

async function loadPluginracks() {
  try { _pr = await api('GET', '/api/pluginracks'); } catch (e) { return; }
  renderPluginracks();
  if (_pr.running) setTimeout(loadPluginracks, 2000);
}

function renderPluginracks() {
  const s = _pr;
  if (!s) return;
  const msg = $('pr-msg');
  msg.classList.remove('err');
  $('pr-state').textContent = s.enabled ? 'on' : 'off';
  $('pr-btn').textContent = s.enabled ? 'Turn off' : 'Turn on';
  $('pr-btn').disabled = !!s.running;
  $('pr-rebuild').disabled = !!s.running || !s.enabled;
  const l = s.last || {};
  let t = s.running ? 'Working...' : s.enabled
    ? 'Every VST3 plugin has its parameters on the encoders, and a rack under User Library.' : 'No racks or parameter lists are written.';
  if (!s.running && s.last_run) {
    t += ' Last run ' + s.last_run + ': ' + (l.written || 0) + ' written, ' + (l.removed || 0) + ' removed.';
    const bad = [].concat(l.err ? [l.err] : [], l.errors || [], (l.failed || []).map(f => 'no map: ' + f));
    if (bad.length) { msg.classList.add('err'); t += ' ' + bad.length + ' problem(s): ' + bad.slice(0, 5).join('; '); }
  }
  msg.textContent = t;
}

async function pluginracksToggle() {
  if (!_pr) return;
  const want = !_pr.enabled;
  if (!confirm(want
    ? "Write one rack per VST3 plugin into Push's browser (User Library > Presets > Instruments > Plugins and Audio Effects > Plugins), and one parameter list per plugin so Push's encoders work without the rack? The first run can take a few minutes."
    : 'Remove every rack and parameter list Push Manager wrote? Your own files stay.')) return;
  try { await api('POST', '/api/pluginracks', JSON.stringify({enabled: want})); }
  catch (e) { toast('Failed: ' + esc(e.message), 'error'); }
  await loadPluginracks();
}

async function pluginracksRebuild() {
  try { await api('POST', '/api/pluginracks/rebuild', '{}'); }
  catch (e) { toast('Failed: ' + esc(e.message), 'error'); }
  await loadPluginracks();
}

// ── Safe start ─────────────────────────────────────────────────────────────
// Bar on every page: why Push Hack's screen is off. System page: "Prepare for
// update". The answer of /api/safestart is the truth, note is what we add.
const SAFE = {
  state: null,
  note: '',        // error, or what a press did. Stays until Dismiss, a press, or a new state
  pressed: false,  // a press worked, the user must turn the Push off and on
  busy: '',        // 'prepare' or 'on' while it runs
  asking: false,
  seq: 0,          // number of the last request. Only its answer counts
  at: 0,           // when state was asked for. 0 = old, ask again
  lost: false,     // last request failed or took too long
  shown: -1000,    // time of the last answer: a double click must not press the next button
};
// ms. on: server gives push-catalog -resume 2 minutes. prepare: -suspend and
// then maybe -resume, 2 minutes each
const SAFE_LIMIT = {state: 4000, on: 130e3, prepare: 250e3};
const SAFE_EVERY = 5000, SAFE_FRESH = 10e3; // poll + limit fit in
const SAFE_SELDOM = 15e3; // nothing to wait for, but an AbletonOS update can begin
const SAFE_POWER = 'Turn your Push off and on with its power button.';
// Prepared for an update, by the word in "prepared". Only "ready" says that the
// update may start. Same texts on the Push: ui_safestart.go
const SAFE_NOT_READY = new Map([
  ['restart',   "Not ready yet: turn your Push off and on with its power button. Then start the update in Push's settings."],
  ['starting',  "Not ready yet: the Push app does not run. Wait until your Push has started."],
  ['unchecked', "Not ready: {{NAME}} cannot check if its screen is off. Do not start the update. Run uninstall.sh from a computer first."],
]);
const SAFE_LOST = 'Push Manager does not answer. Do not start the update until this page says Ready.';
const SAFE_CHECK = 'Checking if your Push is ready for the update. Wait a moment.';
const SAFE_BACK = "Do not start the update. {{NAME}}'s screen is being turned back on.";
const SAFE_BUSY = 'Something else is running (a plugin install, a restart or an update). Try again when it is done.';
const SAFE_BROKEN = "{{NAME}}'s screen is off: a part of it is missing or broken. Run install.sh from a computer.";
const SAFE_HACKS_OFF = 'Some or all of your add-ons are still off.', SAFE_HACKS_ON = 'Turn add-ons back on';
// By the word in "offer". Never say that no update comes: we only read what Ableton logs
const SAFE_OFFER = new Map([
  ['offered', 'An AbletonOS update is offered. Before you start it, press Prepare for update.'],
  ['page',    'The update page of your Push was opened. Before you start an update, press Prepare for update.'],
]);
const SAFE_RUNS = 'An AbletonOS update runs. Let it finish.';
const SAFE_RUNS_ON = "An AbletonOS update runs, and {{NAME}}'s screen is still on. Let it finish. Is the screen of your Push black for 5 minutes after it? Then turn your Push off and on.";
// Map, not an object: the word comes from a file
const SAFE_WHY = new Map([
  ['update',    ["Ready for an AbletonOS update. {{NAME}}'s screen is off.", 'Turn it back on']],
  ['crashes',   ["Live or the Push app stopped several times, so {{NAME}}'s screen is off.", 'Try again']],
  ['version',   ['This AbletonOS version is new to {{NAME}}, so its screen is off.', 'Turn on anyway']],
  ['state',     ["{{NAME}}'s screen is off: its state could not be saved. Check in Files if the storage is full.", 'Try again']],
  ['watcher',   [SAFE_BROKEN, '']],
  ['guard',     [SAFE_BROKEN, '']],
  ['suspended', [SAFE_HACKS_OFF, SAFE_HACKS_ON]],
]);

const safePrepared = s => !!s && !!s.prepared;
const safeRuns = s => !!s && s.offer === 'runs';
const safeOffer = s => s && !s.prepared && SAFE_OFFER.get(s.offer) || '';
// "Ready" only from an answer that is fresh. A wrong one can freeze the Push.
// Date, not performance: it goes on while the computer sleeps.
function safeReady() {
  const age = Date.now() - SAFE.at;
  return !!SAFE.state && SAFE.state.prepared === 'ready' && !SAFE.busy && !SAFE.lost && age >= 0 && age < SAFE_FRESH;
}

// [text, button]
function safeWhy() {
  const s = SAFE.state;
  if (!s) return ['', ''];
  if (safeRuns(s)) return [s.screen === 'on' ? SAFE_RUNS_ON : SAFE_RUNS, '']; // over all: nothing else may be pressed now
  if (!s.reason && safeOffer(s)) return [safeOffer(s), ''];
  if (!s.reason) return [s.screen === 'off' && s.next === 'on' ? SAFE_POWER : '', '']; // Push app was started without it
  if (s.reason === 'suspended' && SAFE.busy === 'prepare') return ['', '']; // not cut short: it runs
  if (safePrepared(s)) {
    if (SAFE.busy === 'on') return [SAFE_BACK, 'Cancel'];
    if (SAFE.lost) return [SAFE_LOST, ''];
    if (s.prepared !== 'ready') return [SAFE_NOT_READY.get(s.prepared) || SAFE_NOT_READY.get('unchecked'), 'Cancel'];
    if (!safeReady()) return [SAFE_CHECK, 'Turn it back on'];
  }
  // comes back at the next start. "state" says that also before a press
  if (s.screen === 'off' && s.next === 'on' && s.reason !== 'suspended' && (SAFE.pressed || s.reason !== 'state')) return [SAFE_POWER, ''];
  const [text, button] = SAFE_WHY.get(s.reason) || ["{{NAME}}'s screen is off (?).", 'Try again'];
  const soon = s.screen === 'on' && s.next === 'off';
  let why = soon ? text.replace('is off', 'will be off after the next start') : text;
  if (soon && s.reason === 'crashes') why += ' ' + SAFE_POWER; // Live can still be crashing
  why = why.replace('(?)', () => `(${s.reason})`); // the word last, and as it is
  if (!button && s.hacks_off) return [why + ' ' + SAFE_HACKS_OFF, SAFE_HACKS_ON]; // the screen cannot come back here, hacks can
  return [why, button];
}

function safeRender() {
  const s = SAFE.state, [why, button] = safeWhy();
  const newest = s && s.reason === 'crashes' && why !== SAFE_POWER && s.newest_plugins || [];
  const part = (id, text) => { plugText(id, text); $(id).hidden = !text; };
  part('safe-note', SAFE.note);
  part('safe-why', why);
  plugText('safe-names', newest.length ? `Newest plugins: ${newest.join(', ')}.` : '');
  $('safe-newest').hidden = !newest.length;
  part('safe-on', button && (SAFE.busy === 'on' ? 'Working...' : button));
  $('safe-on').setAttribute('aria-disabled', String(!!SAFE.busy));
  part('safe-now', why && why === safeOffer(s) && (SAFE.busy ? 'Working...' : 'Prepare for update'));
  $('safe-now').setAttribute('aria-disabled', String(!!SAFE.busy));
  $('safe-dismiss').hidden = !SAFE.note;
  $('safe-bar').hidden = !why && !SAFE.note;
  plugText('safe-say', SAFE.busy ? 'Working...' : [SAFE.note, why, $('safe-names').textContent].filter(Boolean).join(' '));

  plugText('safe-os', s && s.os || '-');
  plugText('safe-msg', SAFE.busy === 'prepare' ? 'Working...'
    : safeRuns(s) ? SAFE_RUNS
    : safeOffer(s) ? safeOffer(s)
    : !safePrepared(s) ? 'Recommended before you update AbletonOS.'
    : safeReady() ? "Ready. Start the update in Push's settings." : why);
  $('safe-prepare').setAttribute('aria-disabled', String(!s || !!SAFE.busy || safePrepared(s) || safeRuns(s)));
}

// fetch with a time limit, over the whole answer. Gives [response, JSON or null].
async function safeFetch(method, path, ms) {
  const stop = new AbortController(), timer = setTimeout(() => stop.abort(), ms);
  try {
    const res = await fetch('/api/safestart' + path, {method, signal: stop.signal, cache: 'no-store'});
    const out = await res.json().catch(e => { if (stop.signal.aborted) throw e; return null; });
    return [res, out];
  } finally { clearTimeout(timer); }
}

async function safeLoad(after = false) {
  if (SAFE.busy && !after) return; // a press loads by itself
  const seq = ++SAFE.seq, at = Date.now();
  let s = null;
  try {
    const [res, out] = await safeFetch('GET', '', SAFE_LIMIT.state);
    if (res.ok && out && typeof out.screen === 'string') s = out;
  } catch (e) {}
  if (seq !== SAFE.seq) return; // a newer one is on its way, or was here
  SAFE.lost = !s;
  if (!s) { safeRender(); return; }
  SAFE.at = document.hidden ? 0 : at;
  // new state, for example after a start: our words are old
  if (JSON.stringify(s) !== JSON.stringify(SAFE.state)) { SAFE.note = ''; SAFE.pressed = false; }
  SAFE.state = s;
  safeRender();
}

// Prepared: the power cycle and the start of the Push app change what the bar
// must say, so look again until it is over. Also until we know the state, and
// while an update is near. Else seldom.
setInterval(() => {
  const near = SAFE.lost || safePrepared(SAFE.state) || SAFE.state && SAFE.state.offer;
  if (document.hidden || !near && Date.now() - SAFE.at < SAFE_SELDOM) return;
  safeRender(); // "Ready" can be too old by now
  safeLoad();
}, SAFE_EVERY);

async function safePost(what) {
  if (SAFE.busy) return;
  const from = document.activeElement, was = SAFE.state;
  SAFE.busy = what;
  SAFE.note = '';
  SAFE.pressed = false;
  SAFE.seq++; // a GET on its way is old
  const asked = Date.now();
  safeRender();
  let bad = '';
  try {
    const [res, answer] = await safeFetch('POST', '/' + what, SAFE_LIMIT[what]), out = answer || {};
    if (res.ok && out.state) { SAFE.state = out.state; SAFE.at = asked; SAFE.lost = false; }
    else bad = out.error || (res.status === 409 ? SAFE_BUSY : 'That did not work (error ' + res.status + ').');
  } catch (e) { bad = PLUG_LOST; }
  if (bad) await safeLoad(true); // clears note and pressed, so our words come after it
  SAFE.busy = '';
  const s = SAFE.state;
  if (bad) SAFE.note = bad;
  else if (what === 'on') { // after prepare the bar says it all
    if (s.next === 'on' && s.screen === 'on') SAFE.note = safePrepared(was) ? 'Cancelled. Nothing else to do.' : 'Nothing else to do.';
    else SAFE.pressed = s.next === 'on';
  }
  SAFE.shown = performance.now();
  safeRender();
  if (safePrepared(s)) safeLoad(); // a slow answer is old already
  const bar = $('safe-bar'), at = document.activeElement;
  if (bar.hidden || at !== from && at !== document.body) return; // the user went on
  bar.scrollIntoView({block: 'nearest'});
  // pressed button is gone: keyboard goes on at the bar
  if (from && ['safe-on', 'safe-now', 'safe-prepare'].includes(from.id)) bar.focus({preventScroll: true});
}

function safeOn() { if (performance.now() - SAFE.shown > 500) safePost('on'); }

async function safePrepare() {
  if (SAFE.asking || $('safe-prepare').getAttribute('aria-disabled') === 'true') return;
  SAFE.asking = true;
  try {
    if (await plugAsk("Add-ons stop now, and {{NAME}}'s screen is off after the next start. Continue?", 'Continue')) await safePost('prepare');
  } finally { SAFE.asking = false; }
}

function safeDismiss() { // its button goes away: keyboard goes on at the bar, or at System
  SAFE.note = '';
  safeRender();
  ($('safe-bar').hidden ? $('btn-stats') : $('safe-bar')).focus({preventScroll: true});
}

document.addEventListener('visibilitychange', () => {
  SAFE.at = 0; // going: the page can come back hours later. Coming: ask first
  safeRender();
  if (!document.hidden) safeLoad();
});
safeRender();
safeLoad();
