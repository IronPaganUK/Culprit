// Hand-rolled SVG charts. Each is drawn for its current pixel width and given a
// matching viewBox, so if the window shrinks before the redraw it scales down
// instead of spilling over its neighbours.
// Colours come from CSS classes so light/dark switches
// live without a redraw. Every chart has hover tooltips and an accessible label.

const NS = 'http://www.w3.org/2000/svg';
export const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);

const pad2 = (n) => String(n).padStart(2, '0');
export const hhmm = (ts) => { const d = new Date(ts); return `${pad2(d.getHours())}:${pad2(d.getMinutes())}`; };
const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
export const dayHHMM = (ts) => { const d = new Date(ts); return `${DAYS[d.getDay()]} ${d.getDate()} ${MONTHS[d.getMonth()]}, ${hhmm(ts)}`; };
export const shortDay = (ts) => { const d = new Date(ts); return `${DAYS[d.getDay()]} ${d.getDate()}`; };

export function fmtDuration(ms) {
  const s = Math.round(Math.max(0, ms) / 1000);
  if (s < 60) return `${s} s`;
  if (s < 3600) { const m = Math.floor(s / 60), r = s % 60; return r ? `${m} min ${pad2(r)} s` : `${m} min`; }
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60);
  return m ? `${h} h ${m} min` : `${h} h`;
}

/** Labels for a time axis spanning [from, to]. */
export function axisLabels(from, to, n = 9) {
  const span = to - from;
  const out = [];
  for (let i = 0; i < n; i++) {
    const t = from + (span * i) / (n - 1);
    if (i === n - 1) { out.push('now'); continue; }
    if (span <= 2 * 3600e3) out.push(hhmm(t));
    else if (span <= 26 * 3600e3) { const d = new Date(t); d.setMinutes(Math.round(d.getMinutes() / 30) * 30); out.push(hhmm(d.getTime())); }
    else out.push(shortDay(t));
  }
  return out;
}

// ---------- Tooltip ----------
let tipEl = null;
export function tip(html, ev) {
  if (!tipEl) { tipEl = document.createElement('div'); tipEl.className = 'tip'; tipEl.setAttribute('role', 'tooltip'); document.body.appendChild(tipEl); }
  if (!html) { tipEl.style.display = 'none'; return; }
  tipEl.innerHTML = html;
  tipEl.style.display = 'block';
  const r = tipEl.getBoundingClientRect();
  let x = ev.clientX + 14, y = ev.clientY + 14;
  if (x + r.width > innerWidth - 8) x = ev.clientX - r.width - 14;
  if (y + r.height > innerHeight - 8) y = ev.clientY - r.height - 14;
  tipEl.style.left = x + 'px'; tipEl.style.top = y + 'px';
}

const levelWord = { ok: 'Working', warn: 'Slow or weak', bad: 'Down', unknown: 'Unknown' };

// ---------- Signal path ----------
export function renderPath(svg, ov) {
  const W = svg.getBoundingClientRect().width || 900, y = 34;
  const nodes = ov.path;
  // Each node sits in the middle of an equal-width column, so the row is centred and labels never spill out.
  const xs = nodes.map((_, i) => (W * (i + 0.5)) / nodes.length);
  const breaks = new Map(ov.breaks.map((b) => [b.link, b]));
  let g = '';
  for (let i = 0; i < nodes.length - 1; i++) {
    const a = xs[i] + 16, b = xs[i + 1] - 16, br = breaks.get(i);
    if (br) {
      const m = (a + b) / 2;
      g += `<line x1="${a}" y1="${y}" x2="${m - 14}" y2="${y}" class="s-ink" stroke-width="2"/>`;
      g += `<line x1="${m + 14}" y1="${y}" x2="${b}" y2="${y}" class="s-ink" stroke-width="2"/>`;
      g += `<path d="M${m - 14},${y} l6,-6 M${m + 14},${y} l-6,6" class="s-ink" stroke-width="2" stroke-linecap="round" fill="none"/>`;
      g += `<text x="${m}" y="${y - 16}" text-anchor="middle" class="f-${br.level}" font-size="12" font-weight="600">${esc(br.caption)}</text>`;
    } else {
      g += `<line x1="${a}" y1="${y}" x2="${b}" y2="${y}" class="s-rule" stroke-width="2" stroke-linecap="round"/>`;
    }
  }
  nodes.forEach((n, i) => {
    const x = xs[i], lv = n.level === 'unknown' ? 'unknown' : n.level;
    g += `<circle cx="${x}" cy="${y}" r="14" class="halo-${lv}" opacity="${lv === 'ok' ? 0.12 : 0.18}"/>`;
    g += `<circle cx="${x}" cy="${y}" r="8" class="f-win s-${lv}" stroke-width="2.5"/>`;
    if (lv === 'bad' || lv === 'warn') g += `<circle cx="${x}" cy="${y}" r="3.5" class="f-${lv}"/>`;
    const anc = 'middle', tx = x;
    g += `<text x="${tx}" y="${y + 30}" text-anchor="${anc}" class="f-ink" font-size="13" font-weight="600">${esc(n.name)}</text>`;
    g += `<text x="${tx}" y="${y + 47}" text-anchor="${anc}" class="${lv === 'bad' ? 'f-bad' : lv === 'warn' ? 'f-warn' : 'f-ink2'}" font-size="12">${esc(n.detail)}</text>`;
    if (n.note) g += `<text x="${tx}" y="${y + 63}" text-anchor="${anc}" class="f-ink3" font-size="11">${esc(n.note)}</text>`;
  });
  // Invisible hit areas so hovering a node explains it in plain words.
  nodes.forEach((n, i) => {
    const w = Math.min(180, W / nodes.length);
    const x0 = xs[i] - w / 2;
    g += `<rect x="${x0}" y="${y - 14}" width="${w}" height="82" fill="transparent" data-i="${i}" style="cursor:help"/>`;
  });
  svg.innerHTML = g;
  svg.setAttribute('viewBox', `0 0 ${W} 106`);
  svg.querySelectorAll('rect[data-i]').forEach((r) => {
    const n = nodes[Number(r.dataset.i)];
    r.addEventListener('mousemove', (e) => tip(`<b>${esc(n.name)}: ${esc(n.detail)}</b><br><span class=m>${esc(n.explain || '')}</span>`, e));
    r.addEventListener('mouseleave', () => tip(null));
  });
  const words = nodes.map((n) => `${n.name}: ${n.detail}. ${n.explain || ''}`).join(' ');
  const brk = ov.breaks.map((b) => `${b.caption} between ${nodes[b.link].name} and ${nodes[b.link + 1].name}`).join('; ');
  svg.setAttribute('aria-label', `Signal path. ${words}.${brk ? ' ' + brk + '.' : ''}`);
}

// ---------- Lanes ----------
export function renderLanes(el, ov) {
  const { from, to } = ov;
  const pct = (t) => ((Math.min(Math.max(t, from), to) - from) / (to - from)) * 100;
  el.innerHTML = '';
  for (const lane of ov.lanes) {
    let b = '';
    for (const gp of ov.gaps) {
      b += `<b class="gap" style="left:${pct(gp.start)}%;width:${pct(gp.end) - pct(gp.start)}%" data-tip="${esc(`<b>${gp.kind === 'asleep' ? 'Computer asleep' : 'Culprit not running'}</b><br><span class=m>${dayHHMM(gp.start)} to ${hhmm(gp.end)}</span>`)}"></b>`;
    }
    for (const s of lane.segments) {
      const w = Math.max(pct(s.end) - pct(s.start), 0);
      b += `<b class="${s.level}" style="left:${pct(s.start)}%;width:max(4px,${w}%)" data-tip="${esc(`<b>${lane.label}: ${levelWord[s.level]}</b><br><span class=m>${dayHHMM(s.start)}, ${fmtDuration(s.end - s.start)}</span>`)}"></b>`;
    }
    const row = document.createElement('div');
    row.className = 'ln';
    row.innerHTML = `<div class="k">${esc(lane.label)}</div><div class="strip${ov.has_data ? '' : ' nodata'}" role="img" aria-label="${esc(`${lane.label}: ${lane.summary}`)}">${b}</div><div class="r">${esc(lane.summary)}</div>`;
    el.appendChild(row);
  }
  el.querySelectorAll('[data-tip]').forEach((n) => {
    n.addEventListener('mousemove', (e) => tip(n.dataset.tip, e));
    n.addEventListener('mouseleave', () => tip(null));
  });
}

// ---------- Network usage: smooth lines with a soft fill ----------
// Download is the filled line, upload a thinner line. The line breaks where
// there's no data (asleep, or Culprit off) rather than drawing across it.
let gradSeq = 0;
export function renderUsage(svg, ov, H = 170) {
  const W = svg.getBoundingClientRect().width || 700, pl = 4, pr = 40, pb = 22, pt = 10;
  const { from, to } = ov, u = ov.usage, bms = u.bucket_ms;
  const inGap = (t) => ov.gaps.some((g) => t + bms / 2 >= g.start && t + bms / 2 <= g.end);
  const pts = u.buckets.filter(([t]) => t >= from - bms && t <= to).map(([t, d, up]) => ({ t: t + bms / 2, d, up, gap: inGap(t) }));
  const peak = Math.max(10, ...pts.filter((p) => !p.gap).map((p) => Math.max(p.d, p.up)));
  const step = niceStep(peak / 3);
  const max = Math.ceil((peak * 1.1) / step) * step;
  const x = (t) => pl + ((W - pl - pr) * (Math.min(Math.max(t, from), to) - from)) / (to - from);
  const yy = (v) => pt + (H - pb - pt) * (1 - v / max);
  const base = H - pb;
  const id = `ug${++gradSeq}`;
  let g = `<defs><linearGradient id="${id}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" class="st-down" stop-opacity=".32"/><stop offset="1" class="st-down" stop-opacity="0"/></linearGradient></defs>`;
  for (let v = 0; v <= max + 1e-9; v += step) {
    g += `<line x1="${pl}" x2="${W - pr}" y1="${yy(v)}" y2="${yy(v)}" class="grid${v === 0 ? ' base' : ''}"/>`;
    if (v > 0) g += `<text x="${W - pr + 6}" y="${yy(v) + 3.5}" class="f-ink3" font-size="10.5">${fmtNum(v)}${v + step > max + 1e-9 ? ' Mbps' : ''}</text>`;
  }
  for (const e of ov.events.filter((e) => e.outage)) {
    const a = x(Math.max(e.start, from)), b = x(Math.min(e.end ?? to, to));
    g += `<rect x="${a}" y="${pt}" width="${Math.max(b - a, 2)}" height="${base - pt}" rx="2" class="f-washbad"/>`;
  }
  for (const gp of ov.gaps) {
    const a = x(Math.max(gp.start, from)), b = x(Math.min(gp.end, to));
    g += `<rect x="${a}" y="${pt}" width="${Math.max(b - a, 0)}" height="${base - pt}" rx="3" class="f-washgap"/>`;
    const word = gp.kind === 'asleep' ? 'computer asleep' : 'Culprit off';
    if (b - a > word.length * 6 + 8) g += `<text x="${(a + b) / 2}" y="${(pt + base) / 2 + 4}" text-anchor="middle" class="f-ink3" font-size="10.5">${word}</text>`;
  }
  // Split into runs of consecutive buckets with data.
  const runs = [];
  let cur = [];
  pts.forEach((p, i) => {
    const prev = pts[i - 1];
    if (p.gap || (prev && p.t - prev.t > bms * 1.5)) { if (cur.length) runs.push(cur); cur = []; }
    if (!p.gap) cur.push(p);
  });
  if (cur.length) runs.push(cur);
  for (const r of runs) {
    const dl = r.map((p) => [x(p.t), yy(p.d)]), ul = r.map((p) => [x(p.t), yy(p.up)]);
    if (r.length === 1) { dl.unshift([dl[0][0] - 2, dl[0][1]]); ul.unshift([ul[0][0] - 2, ul[0][1]]); }
    const dPath = smooth(dl);
    g += `<path d="${dPath} L${dl.at(-1)[0]},${base} L${dl[0][0]},${base} Z" fill="url(#${id})"/>`;
    g += `<path d="${dPath}" class="ln-down"/>`;
    g += `<path d="${smooth(ul)}" class="ln-up"/>`;
  }
  const labels = axisLabels(from, to, 5);
  labels.forEach((t, k) => {
    g += `<text x="${pl + ((W - pl - pr) * k) / 4}" y="${H - 5}" class="f-ink3" font-size="10.5" text-anchor="${k === 0 ? 'start' : k === 4 ? 'end' : 'middle'}">${t}</text>`;
  });
  if (!pts.length) g += `<text x="${(W - pr) / 2}" y="${H / 2}" text-anchor="middle" class="f-ink3" font-size="12">No usage recorded yet</text>`;
  g += `<g class="hover" visibility="hidden"><line class="hover-line" y1="${pt}" y2="${base}"/><circle r="4" class="dot-down"/><circle r="3.5" class="dot-up"/></g>`;
  svg.setAttribute('height', H);
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
  svg.innerHTML = g;
  const real = pts.filter((p) => !p.gap);
  const avg = real.length ? real.reduce((s, p) => s + p.d, 0) / real.length : 0;
  svg.setAttribute('aria-label', `Network usage chart. Average download ${fmtNum(avg)} Mbps, peak ${fmtNum(peak)} Mbps. ${ov.events.filter((e) => e.outage).length} outages shaded.`);
  const hv = svg.querySelector('.hover'), [hl, cd, cu] = hv.children;
  svg.onmousemove = (e) => {
    const rc = svg.getBoundingClientRect(), px = e.clientX - rc.left;
    if (px < pl || px > W - pr) { tip(null); hv.setAttribute('visibility', 'hidden'); return; }
    const t = from + ((px - pl) / (W - pl - pr)) * (to - from);
    const gp = ov.gaps.find((g) => g.start <= t && g.end >= t);
    const out = ov.events.find((ev) => ev.outage && ev.start <= t && (ev.end ?? to) >= t);
    let b = null;
    for (const p of real) if (!b || Math.abs(p.t - t) < Math.abs(b.t - t)) b = p;
    if (b && Math.abs(b.t - t) > bms * 1.5) b = null;
    let h = `<b>${hhmm(t)}</b>`;
    if (gp) h += `<br><span class=m>${gp.kind === 'asleep' ? 'Computer asleep' : 'Culprit wasn’t running'}</span>`;
    else if (b) h += `<br><span class="sw down"></span>Download ${fmtNum(b.d)} Mbps<br><span class="sw up"></span>Upload ${fmtNum(b.up)} Mbps`;
    if (out) h += `<br><span style="color:var(--bad)">${esc(out.what)}</span>`;
    const hx = b && !gp ? x(b.t) : px;
    hl.setAttribute('x1', hx); hl.setAttribute('x2', hx);
    if (b && !gp) { cd.setAttribute('cx', hx); cd.setAttribute('cy', yy(b.d)); cu.setAttribute('cx', hx); cu.setAttribute('cy', yy(b.up)); cd.style.display = cu.style.display = ''; }
    else cd.style.display = cu.style.display = 'none';
    hv.setAttribute('visibility', 'visible');
    tip(h, e);
  };
  svg.onmouseleave = () => { tip(null); hv.setAttribute('visibility', 'hidden'); };
}

// Monotone cubic through the points: smooth, but never overshoots the data
// (no fake dips below zero or bumps above a peak).
function smooth(p) {
  const n = p.length;
  if (n < 3) return `M${p.map((q) => q.join(',')).join(' L')}`;
  const dx = [], m = [], s = [];
  for (let i = 0; i < n - 1; i++) { dx[i] = p[i + 1][0] - p[i][0]; s[i] = (p[i + 1][1] - p[i][1]) / (dx[i] || 1); }
  m[0] = s[0]; m[n - 1] = s[n - 2];
  for (let i = 1; i < n - 1; i++) m[i] = s[i - 1] * s[i] <= 0 ? 0 : (3 * (dx[i - 1] + dx[i])) / ((2 * dx[i] + dx[i - 1]) / s[i - 1] + (dx[i] + 2 * dx[i - 1]) / s[i]);
  let d = `M${p[0][0]},${p[0][1]}`;
  for (let i = 0; i < n - 1; i++) {
    const h = dx[i] / 3;
    d += ` C${p[i][0] + h},${p[i][1] + m[i] * h} ${p[i + 1][0] - h},${p[i + 1][1] - m[i + 1] * h} ${p[i + 1][0]},${p[i + 1][1]}`;
  }
  return d;
}

// ---------- Speed tests over time: same style as the usage chart ----------
// One dot per test joined by a smooth line, with the guarantee as a dashed line.
// Dots under the guarantee are red; the newest test is the larger dot.
export function renderSpeedLine(svg, tests, g, { height = 150 } = {}) {
  const W = svg.getBoundingClientRect().width || 340, H = height, pl = 8, pr = 52, pb = 22, pt = 14;
  const now = Date.now();
  const first = tests.length ? tests[0].ts : now - 86400e3;
  const span = Math.max(now - first, 6 * 3600e3);
  const from = now - span * 1.04, to = now;
  const v = tests.map((t) => t.down_mbps);
  const hi = Math.max(g || 0, ...v, 50);
  const step = niceStep(hi / 3);
  const max = Math.ceil((hi * 1.12) / step) * step;
  const x = (t) => pl + ((W - pl - pr) * (t - from)) / (to - from);
  const yy = (k) => pt + (H - pb - pt) * (1 - k / max);
  const base = H - pb;
  const id = `sg${++gradSeq}`;
  let s = `<defs><linearGradient id="${id}" x1="0" y1="0" x2="0" y2="1"><stop offset="0" class="st-down" stop-opacity=".28"/><stop offset="1" class="st-down" stop-opacity="0"/></linearGradient></defs>`;
  for (let k = 0; k <= max + 1e-9; k += step) {
    s += `<line x1="${pl}" x2="${W - pr}" y1="${yy(k)}" y2="${yy(k)}" class="grid${k === 0 ? ' base' : ''}"/>`;
    if (k > 0) s += `<text x="${W - pr + 6}" y="${yy(k) + 3.5}" class="f-ink3" font-size="10.5">${fmtNum(k)}${k + step > max + 1e-9 ? ' Mbps' : ''}</text>`;
  }
  if (g > 0) {
    s += `<line x1="${pl}" x2="${W - pr}" y1="${yy(g)}" y2="${yy(g)}" class="s-ink2" stroke-width="1.2" stroke-dasharray="4 3"/>`;
    s += `<text x="${W - pr - 4}" y="${yy(g) - 5}" text-anchor="end" class="f-ink2" font-size="10.5">guaranteed ${fmtNum(g)}</text>`;
  }
  const pts = tests.map((t) => [x(t.ts), yy(t.down_mbps)]);
  if (pts.length > 1) {
    const d = smooth(pts);
    s += `<path d="${d} L${pts.at(-1)[0]},${base} L${pts[0][0]},${base} Z" fill="url(#${id})"/>`;
    s += `<path d="${d}" class="ln-down"/>`;
  }
  tests.forEach((t, i) => {
    const bad = g > 0 && t.down_mbps < g, last = i === tests.length - 1;
    if (last) s += `<circle cx="${pts[i][0]}" cy="${pts[i][1]}" r="9" class="${bad ? 'f-bad' : 'f-down'}" opacity="0.18"/>`;
    s += `<circle cx="${pts[i][0]}" cy="${pts[i][1]}" r="${last ? 4.5 : 3}" class="${bad ? 'f-bad' : 'f-down'}" style="stroke:var(--card)" stroke-width="1.5"/>`;
  });
  axisLabels(from, to, 4).forEach((t, k) => {
    s += `<text x="${pl + ((W - pl - pr) * k) / 3}" y="${H - 5}" class="f-ink3" font-size="10.5" text-anchor="${k === 0 ? 'start' : k === 3 ? 'end' : 'middle'}">${t}</text>`;
  });
  if (!tests.length) s += `<text x="${(W - pr) / 2}" y="${H / 2}" text-anchor="middle" class="f-ink3" font-size="12">No speed tests yet</text>`;
  s += `<g class="hover" visibility="hidden"><line class="hover-line" y1="${pt}" y2="${base}"/></g>`;
  svg.setAttribute('height', H);
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
  svg.innerHTML = s;
  const below = g > 0 ? v.filter((k) => k < g).length : 0;
  svg.setAttribute('aria-label', tests.length
    ? `Speed tests over time: ${tests.length} results from ${fmtNum(Math.min(...v))} to ${fmtNum(Math.max(...v))} Mbps${g > 0 ? `, ${below} below the guaranteed ${fmtNum(g)} Mbps` : ''}.`
    : 'No speed tests yet.');
  const hv = svg.querySelector('.hover'), hl = hv.firstChild;
  svg.onmousemove = (e) => {
    const r = svg.getBoundingClientRect(), px = ((e.clientX - r.left) * W) / r.width;
    let best = -1, bd = 1e9;
    pts.forEach((p, i) => { const d = Math.abs(p[0] - px); if (d < bd) { bd = d; best = i; } });
    if (best < 0 || bd > 40) { hv.setAttribute('visibility', 'hidden'); return tip(null); }
    const t = tests[best];
    hl.setAttribute('x1', pts[best][0]); hl.setAttribute('x2', pts[best][0]); hv.setAttribute('visibility', 'visible');
    const vs = g > 0 ? (t.down_mbps < g ? `<br><span style="color:var(--bad)">Below the ${fmtNum(g)} Mbps guarantee</span>` : '') : '';
    tip(`<b>${Math.round(t.down_mbps)} Mbps down</b>, ${Math.round(t.up_mbps)} up<br><span class=m>${dayHHMM(t.ts)} · ${Math.round(t.latency_ms)} ms latency${t.capped ? ' · capped estimate' : ''}${t.trigger === 'manual' ? ' · run by you' : ''}</span>${vs}`, e);
  };
  svg.onmouseleave = () => { tip(null); hv.setAttribute('visibility', 'hidden'); };
}

/** Median download per part of the day, for spotting slow evenings. */
export function byTimeOfDay(tests) {
  const parts = [['Night', 0, 6], ['Morning', 6, 12], ['Afternoon', 12, 18], ['Evening', 18, 24]];
  return parts.map(([name, a, b]) => {
    const v = tests.filter((t) => { const h = new Date(t.ts).getHours(); return h >= a && h < b; }).map((t) => t.down_mbps).sort((p, q) => p - q);
    const median = v.length ? (v.length % 2 ? v[(v.length - 1) / 2] : (v[v.length / 2 - 1] + v[v.length / 2]) / 2) : null;
    return { name, hours: `${pad2(a)}:00–${pad2(b % 24)}:00`, count: v.length, median, min: v.length ? v[0] : null };
  });
}

export const sameDay = (ts) => new Date(ts).toDateString() === new Date().toDateString();

export function niceStep(raw) {
  const p = Math.pow(10, Math.floor(Math.log10(Math.max(raw, 1e-9))));
  const f = raw / p;
  return (f <= 1 ? 1 : f <= 2 ? 2 : f <= 5 ? 5 : 10) * p;
}

export function fmtNum(v) {
  if (v >= 100) return String(Math.round(v));
  if (v >= 10) return String(Math.round(v));
  return v.toFixed(v === 0 ? 0 : 1);
}

// Mini path for the tray popover.
export function renderMiniPath(svg, st, provider) {
  const W = 308, y = 14;
  const names = ['This computer', st.wireless ? 'Wi-Fi' : 'Link', 'Router', provider, 'Internet'];
  const lv = (s) => ({ up: 'ok', degraded: 'warn', down: 'bad' })[s] || 'unknown';
  const levels = ['ok', lv(st.states.wifi), lv(st.states.router), st.states.provider === 'unknown' ? 'ok' : lv(st.states.provider), lv(st.states.internet)];
  const xs = names.map((_, i) => 8 + ((W - 16) * i) / 4);
  let g = '';
  for (let i = 0; i < 4; i++) g += `<line x1="${xs[i] + 6}" x2="${xs[i + 1] - 6}" y1="${y}" y2="${y}" class="s-ink" stroke-width="1.5" ${levels[i + 1] === 'bad' ? 'stroke-dasharray="3 3"' : ''}/>`;
  names.forEach((n, i) => {
    g += `<circle cx="${xs[i]}" cy="${y}" r="5.5" class="f-win s-${levels[i]}" stroke-width="2"/>`;
    g += `<text x="${xs[i]}" y="${y + 22}" text-anchor="${i === 0 ? 'start' : i === 4 ? 'end' : 'middle'}" class="f-ink2" font-size="10.5" dx="${i === 0 ? -6 : i === 4 ? 6 : 0}">${esc(n)}</text>`;
  });
  svg.innerHTML = g;
}
