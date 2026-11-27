import { invoke, listen } from './api.js';
import { renderMiniPath, hhmm, fmtDuration } from './charts.js';

const $ = (s) => document.querySelector(s);
let settings = null;
let summary = '';

async function load() {
  settings = await invoke('get_settings');
  if (settings.appearance !== 'system') document.documentElement.dataset.theme = settings.appearance;
  const ov = await invoke('get_overview', { hours: 24 });
  const last = ov.events.at(-1);
  summary = ov.events.length
    ? `${ov.headline} Last: ${last.what.toLowerCase()} at ${hhmm(last.start)} (${fmtDuration(last.duration_ms)}).`
    : ov.headline;
  draw(await invoke('get_status'));
}

function draw(st) {
  $('#pv-dot').className = 'dot ' + st.level;
  $('#pv-s1').textContent = st.sentence;
  $('#pv-s2').textContent = summary;
  renderMiniPath($('#pv-path'), st, settings?.provider_name || 'Provider');
  $('#pv-speed').disabled = st.speed_test_running;
}

$('#pv-open').addEventListener('click', () => invoke('show_main'));
$('#pv-speed').addEventListener('click', () => invoke('run_speed_test').catch(() => {}));
document.addEventListener('keydown', (e) => { if (e.key === 'Escape') invoke('hide_popover'); });
listen('status', draw);
listen('popover-shown', load);
listen('settings', load);
load();
