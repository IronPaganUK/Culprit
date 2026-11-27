// Hand-rolled SVG charts. Colours come from CSS classes so light/dark switches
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
  const xs = nodes.map((_, i) => 20 + ((W - 40) * i) / (nodes.length - 1));
  const breaks = new Map(ov.breaks.map((b) => [b.link, b]));
  let g = '';
  for (let i = 0; i < nodes.length - 1; i++) {
    const a = xs[i] + 9, b = xs[i + 1] - 9, br = breaks.get(i);
    if (br) {
      const m = (a + b) / 2;
      g += `<line x1="${a}" y1="${y}" x2="${m - 14}" y2="${y}" class="s-ink" stroke-width="2"/>`;
      g += `<line x1="${m + 14}" y1="${y}" x2="${b}" y2="${y}" class="s-ink" stroke-width="2"/>`;
      g += `<path d="M${m - 14},${y} l6,-6 M${m + 14},${y} l-6,6" class="s-ink" stroke-width="2" stroke-linecap="round" fill="none"/>`;
      g += `<text x="${m}" y="${y - 16}" text-anchor="middle" class="f-${br.level}" font-size="12" font-weight="600">${esc(br.caption)}</text>`;
    } else {
      g += `<line x1="${a}" y1="${y}" x2="${b}" y2="${y}" class="s-ink" stroke-width="2"/>`;
    }
  }
  nodes.forEach((n, i) => {
    const x = xs[i], lv = n.level === 'unknown' ? 'unknown' : n.level;
    g += `<circle cx="${x}" cy="${y}" r="8" class="f-win s-${lv}" stroke-width="2.5"/>`;
    if (lv === 'bad' || lv === 'warn') g += `<circle cx="${x}" cy="${y}" r="3.5" class="f-${lv}"/>`;
    const anc = i === 0 ? 'start' : i === nodes.length - 1 ? 'end' : 'middle';
    const tx = i === 0 ? x - 8 : i === nodes.length - 1 ? x + 8 : x;
    g += `<text x="${tx}" y="${y + 30}" text-anchor="${anc}" class="f-ink" font-size="13" font-weight="600">${esc(n.name)}</text>`;
    g += `<text x="${tx}" y="${y + 47}" text-anchor="${anc}" class="${lv === 'bad' ? 'f-bad' : lv === 'warn' ? 'f-warn' : 'f-ink2'}" font-size="12">${esc(n.detail)}</text>`;
  });
  svg.innerHTML = g;
  const words = nodes.map((n) => `${n.name}: ${n.detail} (${levelWord[n.level] || n.level})`).join('; ');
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

// ---------- Network usage: stepped columns, one axis ----------
export function renderUsage(svg, ov, H = 170) {
  const W = svg.getBoundingClientRect().width || 700, pl = 34, pb = 20, pt = 12;
  const { from, to } = ov, u = ov.usage, bms = u.bucket_ms;
  const n = Math.max(1, Math.round((to - from) / bms));
  const peak = Math.max(10, ...u.buckets.map((b) => b[1] + b[2]));
  const step = niceStep(peak / 3);
  const max = Math.ceil(peak / step) * step;
  const x = (t) => pl + ((W - pl) * (t - from)) / (to - from);
  const yy = (v) => pt + (H - pb - pt) * (1 - v / max);
  let g = '';
  for (let v = 0; v <= max + 1e-9; v += step) {
    g += `<line x1="${pl}" x2="${W}" y1="${yy(v)}" y2="${yy(v)}" class="s-rule"/><text x="${pl - 6}" y="${yy(v) + 4}" class="f-ink3" font-size="10.5" text-anchor="end">${fmtNum(v)}</text>`;
  }
  for (const e of ov.events.filter((e) => e.outage)) {
    const a = x(Math.max(e.start, from)), b = x(Math.min(e.end ?? to, to));
    g += `<rect x="${a}" y="${pt}" width="${Math.max(b - a, (W - pl) / n)}" height="${H - pb - pt}" class="f-washbad"/>`;
  }
  for (const gp of ov.gaps) {
    const a = x(Math.max(gp.start, from)), b = x(Math.min(gp.end, to));
    g += `<rect x="${a}" y="${pt}" width="${Math.max(b - a, 0)}" height="${H - pb - pt}" class="f-washgap"/>`;
    if (b - a > 40) g += `<text x="${(a + b) / 2}" y="${pt + 2}" text-anchor="middle" class="f-ink3" font-size="10.5">asleep</text>`;
  }
  const bw = Math.max(1, (W - pl) / n - 1);
  for (const [t, d, up] of u.buckets) {
    if (t < from - bms || t > to) continue;
    const xx = x(t);
    g += `<rect x="${xx}" y="${yy(d + up)}" width="${bw}" height="${Math.max(0, yy(up) - yy(d + up))}" class="f-down"/>`;
    g += `<rect x="${xx}" y="${yy(up)}" width="${bw}" height="${Math.max(0, H - pb - yy(up))}" class="f-up"/>`;
  }
  const labels = axisLabels(from, to, 5);
  labels.forEach((t, k) => {
    g += `<text x="${pl + ((W - pl) * k) / 4}" y="${H - 5}" class="f-ink3" font-size="10.5" text-anchor="${k === 0 ? 'start' : k === 4 ? 'end' : 'middle'}">${t}</text>`;
  });
  if (!u.buckets.length) g += `<text x="${(W + pl) / 2}" y="${H / 2}" text-anchor="middle" class="f-ink3" font-size="12">No usage recorded yet</text>`;
  g += `<line class="hover-line" x1="0" x2="0" y1="${pt}" y2="${H - pb}" visibility="hidden"/>`;
  svg.setAttribute('height', H);
  svg.innerHTML = g;
  const avg = u.buckets.length ? u.buckets.reduce((s, b) => s + b[1], 0) / u.buckets.length : 0;
  svg.setAttribute('aria-label', `Network usage chart. Average download ${fmtNum(avg)} Mbps, peak ${fmtNum(peak)} Mbps. ${ov.events.filter((e) => e.outage).length} outages shaded.`);
  const hl = svg.querySelector('.hover-line');
  svg.onmousemove = (e) => {
    const r = svg.getBoundingClientRect(), px = e.clientX - r.left;
    if (px < pl) { tip(null); hl.setAttribute('visibility', 'hidden'); return; }
    const t = from + ((px - pl) / (W - pl)) * (to - from);
    const b = u.buckets.reduce((best, cur) => (Math.abs(cur[0] + bms / 2 - t) < Math.abs((best?.[0] ?? -1e15) + bms / 2 - t) ? cur : best), null);
    const out = ov.events.find((ev) => ev.outage && ev.start <= t && (ev.end ?? to) >= t);
    const gp = ov.gaps.find((g) => g.start <= t && g.end >= t);
    hl.setAttribute('x1', px); hl.setAttribute('x2', px); hl.setAttribute('visibility', 'visible');
    let h = `<b>${hhmm(t)}</b>`;
    if (gp) h += `<br><span class=m>Computer asleep</span>`;
    else if (b && Math.abs(b[0] + bms / 2 - t) < bms * 1.5) h += `<br>Download ${fmtNum(b[1])} Mbps<br>Upload ${fmtNum(b[2])} Mbps`;
    if (out) h += `<br><span style="color:var(--bad)">${esc(out.what)}</span>`;
    tip(h, e);
  };
  svg.onmouseleave = () => { tip(null); hl.setAttribute('visibility', 'hidden'); };
}

// ---------- Speed against the guarantee: dot plot ----------
export function renderSpeed(svg, ov, H = 300) {
  const W = svg.getBoundingClientRect().width || 340, pl = 34, pb = 22, pt = 8;
  const sp = ov.speed, v = sp.tests.map((t) => t.down_mbps), g = sp.guaranteed;
  let lo = Math.min(...v, g || Infinity), hi = Math.max(...v, g || 0);
  if (!v.length) { lo = 0; hi = g || 500; }
  const step = niceStep(Math.max(hi - lo, 50) / 3);
  const min = Math.max(0, Math.floor((lo - step * 0.6) / step) * step), max = Math.ceil((hi + step * 0.3) / step) * step;
  const x = (i) => (v.length === 1 ? (pl + W) / 2 : pl + 12 + ((W - pl - 24) * i) / Math.max(1, v.length - 1));
  const yy = (k) => pt + (H - pb - pt) * (1 - (k - min) / (max - min));
  let s = '';
  for (let t = min; t <= max + 1e-9; t += step) {
    s += `<line x1="${pl}" x2="${W}" y1="${yy(t)}" y2="${yy(t)}" class="s-rule"/><text x="${pl - 6}" y="${yy(t) + 4}" class="f-ink3" font-size="10.5" text-anchor="end">${fmtNum(t)}</text>`;
  }
  if (g > 0) {
    s += `<line x1="${pl}" x2="${W}" y1="${yy(g)}" y2="${yy(g)}" class="s-ink2" stroke-width="1.5" stroke-dasharray="5 4"/>`;
    s += `<text x="${W}" y="${yy(g) + 15}" text-anchor="end" class="f-ink2" font-size="11">guaranteed ${fmtNum(g)}</text>`;
  }
  if (v.length > 1) s += `<polyline points="${v.map((k, i) => x(i) + ',' + yy(k)).join(' ')}" fill="none" class="s-rule" stroke-width="1.5"/>`;
  sp.tests.forEach((t, i) => {
    const bad = g > 0 && t.down_mbps < g;
    s += `<circle data-i="${i}" cx="${x(i)}" cy="${yy(t.down_mbps)}" r="${bad ? 5 : 4}" class="${bad ? 'f-bad' : 'f-down'} s-win" style="stroke:var(--win)" stroke-width="2"/>`;
    if (bad) s += `<text x="${x(i)}" y="${yy(t.down_mbps) + 18}" text-anchor="middle" class="f-bad" font-size="11">${Math.round(t.down_mbps)}</text>`;
  });
  if (v.length) {
    s += `<text x="${pl}" y="${H - 4}" class="f-ink3" font-size="10.5">${shortDay(sp.tests[0].ts)}</text><text x="${W}" y="${H - 4}" text-anchor="end" class="f-ink3" font-size="10.5">${sameDay(sp.tests.at(-1).ts) ? 'today' : shortDay(sp.tests.at(-1).ts)}</text>`;
  } else {
    s += `<text x="${(W + pl) / 2}" y="${H / 2}" text-anchor="middle" class="f-ink3" font-size="12">No speed tests yet</text>`;
  }
  svg.setAttribute('height', H);
  svg.innerHTML = s;
  svg.setAttribute('aria-label', `Speed test results. ${sp.caption}`);
  svg.onmousemove = (e) => {
    const r = svg.getBoundingClientRect(), px = e.clientX - r.left, py = e.clientY - r.top;
    let best = -1, bd = 1e9;
    sp.tests.forEach((t, i) => { const d = Math.hypot(x(i) - px, yy(t.down_mbps) - py); if (d < bd) { bd = d; best = i; } });
    if (best < 0 || bd > 30) return tip(null);
    const t = sp.tests[best];
    tip(`<b>${Math.round(t.down_mbps)} Mbps down</b>, ${Math.round(t.up_mbps)} up<br><span class=m>${dayHHMM(t.ts)} · ${Math.round(t.latency_ms)} ms latency${t.capped ? ' · capped estimate' : ''}${t.trigger === 'manual' ? ' · run by you' : ''}</span>`, e);
  };
  svg.onmouseleave = () => tip(null);
}

const sameDay = (ts) => new Date(ts).toDateString() === new Date().toDateString();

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
