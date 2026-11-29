import { invoke, listen, pickFolder, openUrl, revealFile, inTauri } from './api.js';
import { esc, hhmm, dayHHMM, fmtDuration, axisLabels, renderPath, renderLanes, renderUsage, renderSpeedLine, byTimeOfDay, sameDay, fmtNum, tip } from './charts.js';

const $ = (s, el = document) => el.querySelector(s);
const state = {
  view: localGet('view') || 'overview',
  hours: Number(localGet('hours') || 24),
  ov: null,
  status: null,
  settings: null,
  info: null,
  sort: { key: 'start', dir: 1 },
  open: new Set(),
};

function localGet(k) { try { return localStorage.getItem('bl.' + k); } catch { return null; } }
function localSet(k, v) { try { localStorage.setItem('bl.' + k, v); } catch { /* private mode */ } }

// ---------------------------------------------------------------------------
// Boot
// ---------------------------------------------------------------------------

async function boot() {
  [state.settings, state.status, state.info] = await Promise.all([invoke('get_settings'), invoke('get_status'), invoke('get_app_info')]);
  applyAppearance(state.settings.appearance);
  $('#range').value = String(state.hours);
  setupTabs();
  $('#range').addEventListener('change', (e) => { state.hours = Number(e.target.value); localSet('hours', state.hours); refresh(); });
  $('#export-btn').addEventListener('click', openExport);
  $('#settings-btn').addEventListener('click', openSettings);
  document.addEventListener('keydown', (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key === ',') { e.preventDefault(); openSettings(); }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'e') { e.preventDefault(); openExport(); }
    if (e.key === 'Escape') closeSheet();
  });
  listen('status', (s) => { state.status = s; statusBar(); livePath(); });
  listen('settings', (s) => { state.settings = s; applyAppearance(s.appearance); refresh(); });
  listen('open-export', openExport);
  listen('event-closed', () => refresh());
  listen('update-available', showUpdate);
  // Charts are drawn at a fixed pixel width, so redraw whenever the window changes
  // size. Both hooks are used because a ResizeObserver alone was sometimes missed.
  let lastW = 0;
  const onResize = debounce(() => {
    const w = $('#main').clientWidth;
    if (w !== lastW && state.ov) { lastW = w; render(); }
  }, 80);
  new ResizeObserver(onResize).observe($('#main'));
  window.addEventListener('resize', onResize);
  statusBar();
  await refresh();
  setInterval(refresh, 30_000);
  if (!state.settings.onboarded && !state.info.demo) openOnboarding();
  const u = await invoke('get_update');
  if (u) showUpdate(u);
}

async function refresh() {
  state.ov = await invoke('get_overview', { hours: state.hours });
  render();
}

function debounce(f, ms) { let t; return (...a) => { clearTimeout(t); t = setTimeout(() => f(...a), ms); }; }

function applyAppearance(a) {
  if (a === 'light' || a === 'dark') document.documentElement.dataset.theme = a;
  else delete document.documentElement.dataset.theme;
}

function setupTabs() {
  const tabs = [...document.querySelectorAll('#tabs button')];
  const select = (b, focus) => {
    tabs.forEach((t) => { const on = t === b; t.setAttribute('aria-selected', on); t.tabIndex = on ? 0 : -1; });
    if (focus) b.focus();
    state.view = b.dataset.view; localSet('view', state.view);
    render();
  };
  tabs.forEach((b) => {
    b.addEventListener('click', () => select(b));
    b.addEventListener('keydown', (e) => {
      const i = tabs.indexOf(b);
      if (e.key === 'ArrowRight') select(tabs[(i + 1) % tabs.length], true);
      if (e.key === 'ArrowLeft') select(tabs[(i + tabs.length - 1) % tabs.length], true);
    });
  });
  const cur = tabs.find((t) => t.dataset.view === state.view) || tabs[0];
  tabs.forEach((t) => { const on = t === cur; t.setAttribute('aria-selected', on); t.tabIndex = on ? 0 : -1; });
  state.view = cur.dataset.view;
}

// ---------------------------------------------------------------------------
// Status bar
// ---------------------------------------------------------------------------

// The signal path shows live round-trip times, so redraw it after every check.
let pathBusy = false;
async function livePath() {
  const svg = document.getElementById('path');
  if (!svg || pathBusy || document.hidden) return;
  pathBusy = true;
  try {
    const ov = await invoke('get_overview', { hours: state.hours });
    state.ov.path = ov.path; state.ov.breaks = ov.breaks;
    renderPath(svg, state.ov);
  } finally { pathBusy = false; }
}

function statusBar() {
  const s = state.status, set = state.settings;
  if (!s || !set) return;
  const nl = document.getElementById('now-line');
  if (nl) nl.outerHTML = nowLine();
  const live = $('#sb-live');
  live.className = 'live ' + (s.level || 'unknown');
  live.lastElementChild.textContent = !s.monitoring ? 'Starting…' : s.open_event ? s.sentence.replace(/\.$/, '') : 'Watching';
  live.title = s.sentence;
  const net = s.wireless ? s.ssid || 'Wi-Fi' : s.iface || 'Wired';
  $('#sb-net').textContent = s.profile_label && s.profile_label !== 'Home' ? `${net} (away from home)` : net;
  $('#sb-plan').textContent = set.plan_name || set.provider_name || 'Provider not set';
  let sp = 'Speed tests off';
  if (s.speed_test_running) sp = 'Running a speed test…';
  else if (s.speed_test_note) sp = s.speed_test_note;
  else if (s.next_speed_test && s.next_speed_test < 8e15) sp = `Next speed test ${hhmm(s.next_speed_test)}`;
  $('#sb-speed').textContent = sp;
  const answered = ['router', 'provider', 'internet'].filter((k) => s.rtt?.[k] != null).length;
  $('#sb-every').textContent = s.monitoring && s.ts
    ? `Last check ${new Date(s.ts).toLocaleTimeString('en-GB')} · every ${set.interval_secs} s`
    : `Checks every ${set.interval_secs} seconds`;
  $('#sb-every').title = `${answered} of 3 checks answered at the last check`;
  live.classList.remove('beat'); void live.offsetWidth; live.classList.add('beat');
}

// ---------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------

function render() {
  const m = $('#main'), ov = state.ov;
  if (!ov) return;
  const keepScroll = m.scrollTop;
  tip(null);
  m.innerHTML = '';
  const c = document.createElement('div');
  c.className = 'c';
  m.appendChild(c);
  if (state.info?.demo) c.insertAdjacentHTML('beforeend', `<span class="demo-note">Demo data. Start Culprit without --demo to monitor your connection.</span>`);
  ({ overview, timeline, speed, usage })[state.view](c, ov);
  m.scrollTop = keepScroll;
}

// "Right now" sits above the headline so it's always clear whether the
// connection is working at this moment, separately from what happened earlier.
function nowLine() {
  const s = state.status;
  if (!s) return '';
  const sentence = !s.monitoring ? 'Starting up…' : s.level === 'ok' ? 'Everything is working right now.' : s.sentence;
  return `<p class="now ${esc(s.level || 'unknown')}" id="now-line"><i></i><span>${esc(sentence)}</span></p>`;
}

function lede(c, ov) {
  c.insertAdjacentHTML('beforeend', `${nowLine()}<h1 class="lede">${esc(ov.headline)}</h1><p class="lede2">${esc(ov.support)}</p>`);
}

function lanesBlock(c, ov) {
  const card = document.createElement('div');
  card.className = 'card';
  card.innerHTML = `<h2>What happened ${esc(ov.range_label)}</h2>`;
  c.appendChild(card);
  c = card;
  c.insertAdjacentHTML('beforeend', `<div class="lanes" id="lanes"></div>
    <div class="ticks" aria-hidden="true"><div></div><div>${axisLabels(ov.from, ov.to).map((t) => `<span>${t}</span>`).join('')}</div><div></div></div>
    <div class="key"><span><i class="k-ok"></i>Working</span><span><i class="k-warn"></i>Slow or weak</span><span><i class="k-bad"></i>Down</span><span><i class="k-gap"></i>Not monitoring (asleep or off)</span></div>`);
  renderLanes($('#lanes', c), ov);
  // The core zooms in while history is shorter than the chosen range; say so.
  const asked = ov.to - state.hours * 3600e3;
  if (ov.watching_since && ov.from > asked + 60e3) {
    c.insertAdjacentHTML('beforeend', `<p class="cap" style="margin:8px 0 0 124px">Showing the time since Culprit started watching at ${esc(hhmm(ov.watching_since))}. The charts widen to the full ${esc($('#range').selectedOptions[0].textContent.toLowerCase())} as it keeps running.</p>`);
  }
}

function overview(c, ov) {
  lede(c, ov);
  c.insertAdjacentHTML('beforeend', `<div class="card"><h2>Right now</h2><div class="path"><svg id="path" role="img"></svg></div></div>`);
  renderPath($('#path', c), ov);
  lanesBlock(c, ov);
  c.insertAdjacentHTML('beforeend', `<div class="lower">
    <div class="card">
      <h2>Network usage</h2>
      <div class="cap">${esc(ov.usage.caption)}</div>
      <div class="chart"><svg id="usage" role="img"></svg></div>
      <div class="key" style="margin:8px 0 0"><span><i class="line" style="background:var(--down)"></i>Download</span><span><i class="line" style="background:var(--up)"></i>Upload</span><span><i style="background:var(--wash-bad);outline:1px solid var(--bad)"></i>Broadband down</span></div>
    </div>
    <div class="card">
      <h2>Speed against your guarantee</h2>
      ${speedSentence(ov)}
      ${ov.speed.tests.length > 1 || !ov.speed.tests.length ? `<div class="cap">${esc(ov.speed.caption)}</div>` : ''}
      <div class="chart" style="margin-top:6px"><svg id="speed" role="img"></svg></div>
      <p class="cap" style="margin-top:8px">${esc(nextTestLine())} <a id="see-speed">See all tests</a></p>
      ${speedTableView(ov)}
    </div>
  </div>
  <div class="card"><h2>Problems ${esc(ov.range_label)}</h2><div id="events"></div></div>`);
  renderUsage($('#usage', c), ov);
  renderSpeedLine($('#speed', c), ov.speed.history || ov.speed.tests, ov.speed.guaranteed);
  $('#see-speed', c).addEventListener('click', () => document.querySelector('[data-view="speed"]').click());
  eventsTable($('#events', c), ov, { limit: 8 });
}

function timeline(c, ov) {
  lede(c, ov);
  lanesBlock(c, ov);
  const s = document.createElement('div');
  s.className = 'section';
  s.innerHTML = `<h2>Every problem ${esc(ov.range_label)}</h2><div class="cap">Select a row for the details Culprit recorded at the time.</div><div id="events"></div>`;
  c.appendChild(s);
  eventsTable($('#events', s), ov, { expandable: true });
}

function speed(c, ov) {
  const sp = ov.speed, st = state.status, set = state.settings;
  const med = sp.median_down != null ? `${Math.round(sp.median_down)} Mbps` : '—';
  const hist = sp.history || sp.tests;
  const g = sp.guaranteed;
  const tod = byTimeOfDay(hist);
  const maxMed = Math.max(g || 0, ...tod.map((p) => p.median || 0), 1);
  const rows = tod.map((p) => {
    if (!p.count) return `<tr><td>${p.name} <span class="cap">${p.hours}</span></td><td colspan="2" class="cap">No tests yet</td></tr>`;
    const bad = g > 0 && p.median < g;
    return `<tr><td>${p.name} <span class="cap">${p.hours}</span></td>
      <td style="width:45%"><div class="bar"><b style="width:${(p.median / maxMed) * 100}%;background:var(${bad ? '--bad' : '--down'})"></b>${g > 0 ? `<s style="left:${(g / maxMed) * 100}%"></s>` : ''}</div></td>
      <td class="tnum">${Math.round(p.median)} Mbps <span class="cap">typical, ${p.count} ${p.count === 1 ? 'test' : 'tests'}${bad ? ' · below guarantee' : ''}</span></td></tr>`;
  }).join('');
  c.insertAdjacentHTML('beforeend', `<h1 class="lede">${hist.length ? `Your connection typically gives you ${esc(med)}.` : 'No speed tests yet.'}</h1>
    <p class="lede2">${esc(sp.caption)}</p>
    <div style="margin:14px 0 4px;display:flex;gap:10px;align-items:center">
      <button class="btn" id="run-test" ${st?.speed_test_running || state.info.demo ? 'disabled' : ''}>${st?.speed_test_running ? 'Running…' : 'Run speed test now'}</button>
      <span class="cap" style="margin:0">${esc(nextTestLine())} ${esc(dataModeLine(set))}</span>
    </div>
    <div class="section"><h2>Every test against the guarantee</h2>
      <div class="cap">Each dot is one test${hist.length > 1 ? ` (${hist.length} in the last 30 days)` : ''}. Red dots came in under the dashed guarantee line. Hover over a dot for the details.</div>
      <div class="chart"><svg id="speed" role="img"></svg></div></div>
    <div class="section"><h2>By time of day</h2>
      <div class="cap">Networks are busiest in the evening. If evenings are much slower than the rest of the day, that’s worth mentioning to your provider.</div>
      <table class="tod">${rows}</table></div>
    <div class="section"><h2>All tests</h2>${speedTable({ ...sp, tests: hist }, true)}</div>`);
  renderSpeedLine($('#speed', c), hist, g, { height: 220 });
  $('#run-test', c).addEventListener('click', async (e) => {
    e.target.disabled = true; e.target.textContent = 'Running…';
    try { await invoke('run_speed_test'); } catch (err) { alert(err); }
    setTimeout(refresh, 45_000);
  });
}

// One plain sentence about the latest test, for the Overview.
function speedSentence(ov) {
  const t = ov.speed.tests.at(-1), g = ov.speed.guaranteed;
  if (!t) return '';
  const when = sameDay(t.ts) ? `at ${hhmm(t.ts)}` : dayHHMM(t.ts);
  const vs = g > 0 ? (t.down_mbps < g ? `, <b style="color:var(--bad)">below</b> the ${fmtNum(g)} Mbps you were promised` : `, above the ${fmtNum(g)} Mbps you were promised`) : '';
  return `<p style="font-size:14px;margin:2px 0 4px">Latest test: <b>${Math.round(t.down_mbps)} Mbps</b> ${esc(when)}${vs}.</p>`;
}

function nextTestLine() {
  const s = state.status;
  if (!s || state.settings?.data_mode === 'off') return 'Scheduled tests are off.';
  if (s.speed_test_running) return 'A test is running now.';
  if (s.speed_test_note) return s.speed_test_note + '.';
  return s.next_speed_test && s.next_speed_test < 8e15 ? `Next test at ${hhmm(s.next_speed_test)}.` : '';
}

function dataModeLine(set) {
  const m = { light: 'Light: 2 tests a day, up to 25 MB each', standard: 'Standard: 4 tests a day, up to 100 MB each', off: 'Scheduled tests are off' }[set.data_mode];
  return `${m}. Tests pause on metered connections and wait while you’re busy.`;
}

async function usage(c, ov) {
  const u = ov.usage;
  c.insertAdjacentHTML('beforeend', `<h1 class="lede">Culprit used ${esc(fmtBytes(u.self_today))} of data today.</h1>
    <p class="lede2">That’s its own checks and speed tests. Everything else in the chart is the rest of this computer.</p>
    <div class="section"><h2>Network usage</h2><div class="cap">${esc(u.caption)}</div><div class="chart"><svg id="usage" role="img"></svg></div>
    <div class="key" style="margin:8px 0 0"><span><i class="line" style="background:var(--down)"></i>Download</span><span><i class="line" style="background:var(--up)"></i>Upload</span><span><i style="background:var(--wash-bad);outline:1px solid var(--bad)"></i>Broadband down</span><span><i style="background:var(--wash-gap)"></i>Asleep</span></div>
    ${usageTableView(ov)}</div>
    <div class="section"><h2>About this app’s network activity</h2><div class="cap">These are the only things Culprit sends over the network. Nothing about you or your browsing leaves this computer.</div><div id="activity"></div></div>`);
  renderUsage($('#usage', c), ov, 220);
  const a = await invoke('get_network_activity');
  $('#activity', c).innerHTML = `<table class="act"><thead><tr><th>What</th><th>Where to</th><th>How often</th></tr></thead><tbody>${a.items
    .map((i) => `<tr><td>${esc(i.what)}</td><td class="tnum">${esc(i.target)}</td><td>${esc(i.how_often)}</td></tr>`).join('')}</tbody></table>
    <p class="cap" style="margin-top:8px">Culprit itself: ${esc(a.today)} today, ${esc(a.week)} in the last 7 days.</p>`;
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

const faultColor = (r) => (r.level === 'bad' ? 'var(--bad)' : 'var(--warn)');

function eventsTable(el, ov, { limit = 0, expandable = false } = {}) {
  const multiDay = ov.to - ov.from > 26 * 3600e3;
  const { key, dir } = state.sort;
  let rows = [...ov.events].sort((a, b) => {
    const va = key === 'fault' ? a.fault : key === 'duration' ? a.duration_ms : a.start;
    const vb = key === 'fault' ? b.fault : key === 'duration' ? b.duration_ms : b.start;
    return (va > vb ? 1 : va < vb ? -1 : 0) * dir;
  });
  const total = rows.length;
  if (limit && rows.length > limit) rows = rows.slice(0, limit);
  const th = (k, label, w) => {
    const sort = state.sort.key === k ? (state.sort.dir > 0 ? 'ascending' : 'descending') : null;
    return `<th style="${w ? `width:${w}px` : ''}" ${sort ? `aria-sort="${sort}"` : ''}>${k ? `<button data-sort="${k}">${label}</button>` : label}</th>`;
  };
  let body = rows.map((r) => {
    const open = state.open.has(r.id);
    const ongoing = r.end == null ? ' (ongoing)' : '';
    let tr = `<tr data-id="${r.id}" ${expandable ? `tabindex="0" aria-expanded="${open}"` : ''} class="${open ? 'sel' : ''}">
      <td>${multiDay ? esc(dayHHMM(r.start)) : esc(r.time)}</td><td>${esc(r.what)}</td><td>${esc(fmtDuration(r.duration_ms))}${ongoing}</td>
      <td><span class="f"><i style="background:${faultColor(r)}"></i>${esc(r.fault)}</span></td></tr>`;
    if (expandable && open) {
      const s = r.states, ev = [];
      ev.push(s.wifi === 'down' ? 'Wi-Fi was down' : s.rssi_dbm != null ? `Wi-Fi was up (${String(s.rssi_dbm).replace('-', '−')} dBm)` : 'Cable connection was up');
      ev.push(`router ${s.router === 'down' ? 'not answering' : 'answering'}`);
      ev.push(`${ov.provider} hop ${s.provider === 'down' ? 'silent' : s.provider === 'unknown' ? 'not checked' : 'answering'}`);
      ev.push(`internet ${s.internet === 'down' ? 'unreachable' : s.internet === 'degraded' ? 'slow' : 'reachable'}`);
      tr += `<tr class="ev-detail"><td></td><td colspan="3">${esc(r.sentence)} Started ${esc(dayHHMM(r.start))}${r.end ? `, ended ${esc(hhmm(r.end))}` : ''}.<br><span class="cap">At the time: ${esc(ev.join(', '))}.</span></td></tr>`;
    }
    return tr;
  }).join('');
  if (!total) body = `<tr><td colspan="4" class="empty">${state.ov.has_data ? `No problems ${esc(ov.range_label)}.` : 'Nothing recorded yet.'}</td></tr>`;
  el.innerHTML = `<table class="events"><thead><tr>${th('start', 'Time', multiDay ? 150 : 70)}${th('', 'What happened')}${th('duration', 'How long', 100)}${th('fault', 'Fault', 120)}</tr></thead><tbody>${body}</tbody></table>
    ${limit && total > limit ? `<p class="cap" style="margin-top:6px">${total - limit} more. <a id="see-all">See all in Timeline</a></p>` : ''}`;
  el.querySelectorAll('[data-sort]').forEach((b) => b.addEventListener('click', () => {
    const k = b.dataset.sort;
    state.sort = { key: k, dir: state.sort.key === k ? -state.sort.dir : k === 'start' ? 1 : -1 };
    eventsTable(el, ov, { limit, expandable });
  }));
  $('#see-all', el)?.addEventListener('click', () => document.querySelector('[data-view="timeline"]').click());
  if (expandable) el.querySelectorAll('tr[data-id]').forEach((tr) => {
    const toggle = () => { const id = Number(tr.dataset.id); state.open.has(id) ? state.open.delete(id) : state.open.add(id); eventsTable(el, ov, { limit, expandable }); el.querySelector(`tr[data-id="${id}"]`)?.focus(); };
    tr.addEventListener('click', toggle);
    tr.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); toggle(); } });
  });
}

function speedTable(sp, full) {
  if (!sp.tests.length) return `<p class="cap">No tests yet.</p>`;
  const g = sp.guaranteed;
  return `<table><thead><tr><th>When</th><th>Download</th>${full ? '<th>Upload</th><th>Latency</th><th>Data used</th>' : ''}<th>Against guarantee</th></tr></thead><tbody>${[...sp.tests].reverse().map((t) => `<tr>
    <td>${esc(dayHHMM(t.ts))}</td><td>${Math.round(t.down_mbps)} Mbps${t.capped ? ' <span class="cap">(capped estimate)</span>' : ''}</td>
    ${full ? `<td>${Math.round(t.up_mbps)} Mbps</td><td>${Math.round(t.latency_ms)} ms</td><td>${fmtBytes(t.bytes_used)}</td>` : ''}
    <td>${g > 0 ? (t.down_mbps < g ? `<span class="f"><i style="background:var(--bad)"></i>Below</span>` : `<span class="f"><i style="background:var(--ok)"></i>Above</span>`) : '—'}</td></tr>`).join('')}</tbody></table>`;
}

function speedTableView(ov) {
  return `<details class="tv"><summary>Show as table</summary>${speedTable(ov.speed, false)}</details>`;
}

function usageTableView(ov) {
  const rows = ov.usage.buckets.filter((b) => b[1] + b[2] > 0).slice(-48).reverse();
  return `<details class="tv"><summary>Show as table</summary><table><thead><tr><th>From</th><th>Download</th><th>Upload</th></tr></thead><tbody>${rows
    .map((b) => `<tr><td>${esc(dayHHMM(b[0]))}</td><td>${fmtNum(b[1])} Mbps</td><td>${fmtNum(b[2])} Mbps</td></tr>`).join('')}</tbody></table></details>`;
}

function fmtBytes(b) {
  if (b >= 1e9) return (b / 1e9).toFixed(1) + ' GB';
  if (b >= 1e6) return (b / 1e6).toFixed(1) + ' MB';
  if (b >= 1e3) return Math.round(b / 1e3) + ' KB';
  return b + ' bytes';
}

// ---------------------------------------------------------------------------
// Sheets
// ---------------------------------------------------------------------------

let sheetEl = null, lastFocus = null;
function openSheet(html, { wide = false, dismissable = true } = {}) {
  const replacing = !!sheetEl;
  if (sheetEl) { sheetEl.remove(); sheetEl = null; }
  if (!replacing) lastFocus = document.activeElement;
  sheetEl = document.createElement('div');
  sheetEl.className = 'scrim';
  sheetEl.innerHTML = `<div class="sheet${wide ? ' wide' : ''}" role="dialog" aria-modal="true">${html}</div>`;
  sheetEl.dataset.dismissable = dismissable;
  document.body.appendChild(sheetEl);
  sheetEl.addEventListener('mousedown', (e) => { if (e.target === sheetEl && dismissable) closeSheet(); });
  sheetEl.addEventListener('keydown', trapFocus);
  setTimeout(() => sheetEl?.querySelector('input,select,textarea,button.primary,button')?.focus(), 20);
  return sheetEl.firstElementChild;
}
function closeSheet() {
  if (!sheetEl || sheetEl.dataset.dismissable === 'false') return;
  sheetEl.remove(); sheetEl = null; lastFocus?.focus?.();
  // An update found while another sheet was open waits until it closes.
  if (waitingUpdate) { const u = waitingUpdate; waitingUpdate = null; showUpdate(u); }
}
function forceCloseSheet() { if (sheetEl) { sheetEl.dataset.dismissable = 'true'; closeSheet(); } }
function trapFocus(e) {
  if (e.key !== 'Tab') return;
  const f = [...sheetEl.querySelectorAll('input,select,textarea,button,a,[tabindex="0"]')].filter((x) => !x.disabled && x.offsetParent);
  if (!f.length) return;
  if (e.shiftKey && document.activeElement === f[0]) { e.preventDefault(); f.at(-1).focus(); }
  else if (!e.shiftKey && document.activeElement === f.at(-1)) { e.preventDefault(); f[0].focus(); }
}

function wireLinks(el) {
  el.querySelectorAll('[data-url]').forEach((a) => {
    a.href = a.dataset.url;
    a.addEventListener('click', (e) => {
      e.preventDefault();
      openUrl(a.dataset.url).catch((err) => alert(`Couldn’t open the link. It’s ${a.dataset.url}

${err}`));
    });
  });
}

const OFCOM_SPEED = 'https://www.ofcom.org.uk/phones-and-broadband/broadband-and-mobile-coverage/broadband-speeds';
const DATA_MODES = [
  ['standard', 'Standard', '4 speed tests a day, about 400 MB a day. Best for home broadband.'],
  ['light', 'Light', '2 smaller tests a day, about 50 MB a day. For limited or mobile data.'],
  ['off', 'Off', 'No speed tests. Monitoring alone uses about 10 MB a day.'],
];

// ----- Onboarding -----
function openOnboarding() {
  const s = { ...state.settings };
  let step = 0;
  const isMac = state.info.os === 'macos';
  const steps = [
    () => `<h1>Who provides your broadband?</h1><p class="sub">Culprit uses this to say where each problem was, in plain English.</p>
      <div class="form"><label for="ob-prov">Provider</label><div><input id="ob-prov" type="text" placeholder="e.g. BT, Virgin Media, Sky" value="${esc(s.provider_name)}"></div>
      <label for="ob-plan">Package <span class="cap">(optional)</span></label><div><input id="ob-plan" type="text" placeholder="e.g. BT Full Fibre 500" value="${esc(s.plan_name)}"></div></div>`,
    () => `<h1>What speed were you promised?</h1><p class="sub">Your <b>minimum guaranteed download speed</b> is on the contract summary or the welcome email from your provider. Culprit marks any speed test that comes in below it.</p>
      <div class="form"><label for="ob-g">Minimum guaranteed</label><div><input id="ob-g" type="number" min="0" step="1" style="width:110px" value="${s.guaranteed_mbps || ''}"> Mbps
      <div class="help"><a data-url="${OFCOM_SPEED}">Where do I find it?</a> You can skip this and add it later.</div></div></div>`,
    () => `<h1>How much data can it use?</h1><p class="sub">Monitoring itself is tiny. Speed tests are the only heavy part, so you choose.</p>
      <div class="choice" role="radiogroup">${DATA_MODES.map(([v, l, d]) => `<label><input type="radio" name="dm" value="${v}" ${s.data_mode === v ? 'checked' : ''}> <span><b>${l}</b> <span class="m">${d}</span></span></label>`).join('')}</div>
      <div style="margin-top:14px" class="choice">
        <label class="check"><input type="checkbox" id="ob-login" ${s.launch_at_login ? 'checked' : ''}> Start Culprit when I log in, so it can catch drops at any time</label>
        <label class="check"><input type="checkbox" id="ob-notify" ${s.notifications ? 'checked' : ''}> Tell me when my connection drops</label>
      </div>
      <div class="note">Speed tests use Cloudflare’s public speed test service (speed.cloudflare.com), which sees your IP address like any website. Once a day Culprit also checks GitHub for a newer version, and asks before installing it. Everything Culprit records stays on this computer. Closing the window keeps it watching from the ${isMac ? 'menu bar' : 'system tray'}.${isMac ? ' On the next screen macOS may ask for Location Services: Culprit only uses it to read your Wi-Fi network name, and works without it.' : ''}</div>`,
  ];
  const read = () => {
    if (step === 0) { s.provider_name = $('#ob-prov').value.trim(); s.plan_name = $('#ob-plan').value.trim(); }
    if (step === 1) s.guaranteed_mbps = Number($('#ob-g').value) || 0;
    if (step === 2) { s.data_mode = document.querySelector('input[name=dm]:checked')?.value || 'standard'; s.launch_at_login = $('#ob-login').checked; s.notifications = $('#ob-notify').checked; }
  };
  const draw = () => {
    const el = openSheet(`<div class="body"><div class="steps">${steps.map((_, i) => `<i class="${i <= step ? 'on' : ''}"></i>`).join('')}</div>${steps[step]()}</div>
      <div class="foot"><span class="left">Step ${step + 1} of 3</span>${step < 2 ? '<button class="btn" id="ob-skip">Skip</button>' : ''}${step ? '<button class="btn" id="ob-back">Back</button>' : ''}<button class="btn primary" id="ob-next">${step === 2 ? 'Start watching' : 'Continue'}</button></div>`, { dismissable: false });
    wireLinks(el);
    $('#ob-back', el)?.addEventListener('click', () => { read(); step--; draw(); });
    $('#ob-skip', el)?.addEventListener('click', () => { step++; draw(); });
    $('#ob-next', el).addEventListener('click', async () => {
      read();
      if (step < 2) { step++; draw(); return; }
      s.onboarded = true;
      state.settings = await invoke('save_settings', { settings: s });
      forceCloseSheet(); statusBar(); refresh();
    });
    el.addEventListener('keydown', (e) => { if (e.key === 'Enter' && e.target.tagName === 'INPUT') $('#ob-next', el).click(); });
  };
  draw();
}

// ----- Settings -----
async function openSettings() {
  const s = { ...state.settings };
  const act = await invoke('get_network_activity');
  const el = openSheet(`<div class="body"><h1>Settings</h1><p class="sub">Changes apply straight away.</p>
    <div class="form">
      <h3>Your broadband</h3>
      <label for="st-prov">Provider</label><div><input id="st-prov" type="text" value="${esc(s.provider_name)}" placeholder="e.g. BT"></div>
      <label for="st-plan">Package</label><div><input id="st-plan" type="text" value="${esc(s.plan_name)}" placeholder="e.g. BT Full Fibre 500"></div>
      <label for="st-g">Minimum guaranteed speed</label><div><input id="st-g" type="number" min="0" style="width:110px" value="${s.guaranteed_mbps || ''}"> Mbps <div class="help"><a data-url="${OFCOM_SPEED}">Where do I find it?</a></div></div>

      <h3>Monitoring</h3>
      <label for="st-int">Check every</label><div><input id="st-int" type="range" min="2" max="30" step="1" value="${s.interval_secs}"> <span id="st-int-v" class="tnum">${s.interval_secs} seconds</span><div class="help">Shorter catches brief drops; longer uses less data.</div></div>
      <span class="lbl">Speed tests</span><div class="choice" role="radiogroup" aria-label="Speed tests">${DATA_MODES.map(([v, l, d]) => `<label><input type="radio" name="st-dm" value="${v}" ${s.data_mode === v ? 'checked' : ''}> <span>${l} <span class="m">${d}</span></span></label>`).join('')}</div>
      <span class="lbl">Culprit itself</span><div>${esc(act.today)} today, ${esc(act.week)} in the last 7 days <div class="help">Measured from the checks it sends. See Usage for the full list.</div></div>

      <h3>Appearance and start-up</h3>
      <label for="st-app">Appearance</label><div><select id="st-app" class="field" style="width:160px">${[['system', 'System'], ['light', 'Light'], ['dark', 'Dark']].map(([v, l]) => `<option value="${v}" ${s.appearance === v ? 'selected' : ''}>${l}</option>`).join('')}</select></div>
      <span class="lbl"></span><div class="choice">
        <label class="check"><input type="checkbox" id="st-login" ${s.launch_at_login ? 'checked' : ''}> Start when I log in</label>
        <label class="check"><input type="checkbox" id="st-awake" ${s.keep_awake ? 'checked' : ''}> Keep this computer awake so Culprit can keep watching</label>
        <div class="help" style="margin:-2px 0 0 22px">A sleeping computer switches its network off, so nothing can be checked. This stops it sleeping on its own. Closing a laptop lid or choosing Sleep still sleeps it, and it uses more power.</div>
        <label class="check"><input type="checkbox" id="st-notify" ${s.notifications ? 'checked' : ''}> Notify me when the connection drops</label>
        <label class="check"><input type="checkbox" id="st-upd" ${s.check_updates ? 'checked' : ''}> Check for updates</label>
        <div class="help" style="margin:-2px 0 0 22px">Once a day, from GitHub. Culprit always asks before installing anything. <a id="st-check">Check now</a> <span id="st-check-out"></span></div></div>

      <h3>For the complaint pack (optional)</h3>
      <div class="full cap" style="margin:-4px 0 2px">Stored only on this computer and only written into exports.</div>
      <label for="st-name">Your name</label><div><input id="st-name" type="text" value="${esc(s.your_name)}"></div>
      <label for="st-acc">Account reference</label><div><input id="st-acc" type="text" value="${esc(s.account_ref)}"></div>
      <label for="st-addr">Address</label><div><textarea id="st-addr" rows="2">${esc(s.address)}</textarea></div>

      <h3>About</h3>
      <span class="lbl">Version</span><div>Culprit ${esc(state.info.version)}${state.info.demo ? ' (demo data)' : ''}</div>
      <span class="lbl">Data</span><div class="cap" style="word-break:break-all">${esc(state.info.db_path)}</div>
      <span class="lbl"></span><div class="cap">Culprit’s logs support a complaint but don’t replace your provider’s own line or speed tests. No accounts, no telemetry.</div>
    </div></div>
    <div class="foot"><button class="btn" id="st-cancel">Cancel</button><button class="btn primary" id="st-save">Done</button></div>`, { wide: true });
  wireLinks(el);
  $('#st-int', el).addEventListener('input', (e) => ($('#st-int-v', el).textContent = `${e.target.value} seconds`));
  $('#st-app', el).addEventListener('change', (e) => applyAppearance(e.target.value));
  $('#st-check', el).addEventListener('click', async () => {
    const out = $('#st-check-out', el);
    out.textContent = 'Checking…';
    try {
      const u = await invoke('check_for_updates');
      if (!u) { out.textContent = `You have the latest version (${state.info.version}).`; return; }
      out.innerHTML = `Culprit ${esc(u.version)} is available. <a id="st-see">Update…</a>`;
      $('#st-see', el).addEventListener('click', () => showUpdate(u, true));
    } catch (e) { out.textContent = `Couldn’t check: ${e}`; }
  });
  $('#st-cancel', el).addEventListener('click', () => { applyAppearance(state.settings.appearance); closeSheet(); });
  $('#st-save', el).addEventListener('click', async () => {
    Object.assign(s, {
      provider_name: $('#st-prov', el).value.trim(), plan_name: $('#st-plan', el).value.trim(),
      guaranteed_mbps: Number($('#st-g', el).value) || 0, interval_secs: Number($('#st-int', el).value),
      data_mode: el.querySelector('input[name=st-dm]:checked').value, appearance: $('#st-app', el).value,
      launch_at_login: $('#st-login', el).checked, check_updates: $('#st-upd', el).checked, notifications: $('#st-notify', el).checked, keep_awake: $('#st-awake', el).checked,
      your_name: $('#st-name', el).value.trim(), account_ref: $('#st-acc', el).value.trim(), address: $('#st-addr', el).value.trim(),
    });
    state.settings = await invoke('save_settings', { settings: s });
    closeSheet(); statusBar(); refresh();
  });
}

// ----- Updates -----
let waitingUpdate = null;
function showUpdate(u, asked = false) {
  if (!u) return;
  if (sheetEl && !asked) {
    if (!sheetEl.querySelector('#up-go')) waitingUpdate = u;
    return;
  }
  const el = openSheet(`<div class="body"><h1>Culprit ${esc(u.version)} is available</h1>
    <p class="sub">You have version ${esc(u.current)}. <a data-url="${esc(u.url)}">See what’s new</a></p>
    ${u.can_install ? '' : '<div class="note">This copy was installed from a .deb or .rpm package, so it can’t update itself. Download the new package from the release page.</div>'}
    <div class="files" id="up-out" aria-live="polite"></div></div>
    <div class="foot"><label class="check left"><input type="checkbox" id="up-off"> Don’t check for updates</label>
      <button class="btn" id="up-skip">Skip this version</button><button class="btn" id="up-later">Not now</button>
      <button class="btn primary" id="up-go">${u.can_install ? 'Update now' : 'Download'}</button></div>`);
  wireLinks(el);
  const save = async (extra) => {
    const s = { ...state.settings, ...extra };
    if ($('#up-off', el).checked) s.check_updates = false;
    state.settings = await invoke('save_settings', { settings: s });
  };
  $('#up-later', el).addEventListener('click', async () => { await save({}); closeSheet(); });
  $('#up-skip', el).addEventListener('click', async () => { await save({ skipped_version: u.version }); closeSheet(); });
  $('#up-go', el).addEventListener('click', async () => {
    if (!u.can_install) { openUrl(u.url); await save({}); closeSheet(); return; }
    const out = $('#up-out', el);
    el.querySelectorAll('button, input').forEach((b) => (b.disabled = true));
    sheetEl.dataset.dismissable = 'false';
    out.textContent = 'Downloading…';
    const stop = listen('update-progress', (p) => {
      out.textContent = p.total && p.done < p.total
        ? `Downloading… ${Math.round((p.done / p.total) * 100)}%`
        : 'Installing. Culprit will close and open again by itself.';
    });
    try {
      await invoke('install_update');
    } catch (e) {
      stop();
      out.innerHTML = `<span style="color:var(--bad)">Couldn’t update: ${esc(e)}</span> <a data-url="${esc(u.url)}">Download it from GitHub instead</a>`;
      wireLinks(out);
      el.querySelectorAll('button, input').forEach((b) => (b.disabled = false));
      sheetEl.dataset.dismissable = 'true';
    }
  });
}

// ----- Export -----
function openExport() {
  const s = state.settings;
  const el = openSheet(`<div class="body"><h1>Export complaint pack</h1>
    <p class="sub">A printable PDF with a summary, timeline, speed chart and every drop on ${esc(s.provider_name || 'your provider')}’s side, plus CSV files of the raw data.</p>
    <div class="form">
      <label for="ex-days">Period</label><div><select id="ex-days" class="field" style="width:200px"><option value="7">Last 7 days</option><option value="14" selected>Last 14 days</option><option value="30">Last 30 days</option><option value="90">Last 90 days</option></select></div>
      <span class="lbl">Included</span><div class="cap" style="font-size:12.5px">${[s.your_name && 'your name', s.account_ref && 'account reference', s.address && 'address'].filter(Boolean).join(', ') || 'No personal details'}. <a id="ex-edit">Edit in Settings</a></div>
    </div>
    <div class="note">Generated from measurements on this computer. It supports a complaint but doesn’t replace your provider’s own tests, and it isn’t legal advice.</div>
    <div class="files" id="ex-out"></div></div>
    <div class="foot"><button class="btn" id="ex-cancel">Close</button><button class="btn primary" id="ex-go">Choose folder and export…</button></div>`);
  $('#ex-cancel', el).addEventListener('click', closeSheet);
  $('#ex-edit', el).addEventListener('click', () => { closeSheet(); openSettings(); });
  $('#ex-go', el).addEventListener('click', async () => {
    const dir = await pickFolder();
    if (!dir) return;
    const out = $('#ex-out', el);
    try {
      const files = await invoke('export_pack', { days: Number($('#ex-days', el).value), dir });
      out.innerHTML = `<p style="color:var(--ink)">Saved ${files.length} files:</p>${files.map((f) => `<div>${esc(f)}</div>`).join('')}<p style="margin-top:8px"><button class="btn" id="ex-show">Show in folder</button></p>`;
      $('#ex-show', el).addEventListener('click', () => revealFile(files[0]));
      $('#ex-go', el).textContent = 'Export again…';
    } catch (e) {
      out.innerHTML = `<p style="color:var(--bad)">Couldn’t export: ${esc(e)}</p>`;
    }
  });
}

boot().catch((e) => {
  document.getElementById('main').innerHTML = `<div class="c"><h1 class="lede">Culprit couldn’t start its display.</h1><p class="lede2">${esc(e?.message || e)}</p></div>`;
  console.error(e);
});
if (!inTauri) console.info('Culprit UI running outside Tauri with mock data.');
