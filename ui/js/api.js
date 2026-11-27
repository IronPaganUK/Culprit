// Thin bridge to the Rust core. Outside Tauri (plain browser) it falls back to
// a dev mock so the UI can be worked on without building the app.

const T = window.__TAURI__;
export const inTauri = !!(T && T.core);

let mock = null;
async function getMock() {
  if (!mock) mock = await import('../dev/mock.js');
  return mock;
}

export async function invoke(cmd, args = {}) {
  if (inTauri) return T.core.invoke(cmd, args);
  return (await getMock()).invoke(cmd, args);
}

export function listen(event, cb) {
  if (inTauri) {
    let un = null;
    T.event.listen(event, (e) => cb(e.payload)).then((u) => (un = u));
    return () => un && un();
  }
  getMock().then((m) => m.listen(event, cb));
  return () => {};
}

export async function pickFolder() {
  if (!inTauri) return 'C:\\Users\\you\\Documents';
  if (T.dialog?.open) return T.dialog.open({ directory: true, title: 'Choose where to save the complaint pack' });
  return T.core.invoke('plugin:dialog|open', { options: { directory: true, title: 'Choose where to save the complaint pack' } });
}

export async function openUrl(url) {
  if (!inTauri) return window.open(url, '_blank');
  if (T.opener?.openUrl) return T.opener.openUrl(url);
  return T.core.invoke('plugin:opener|open_url', { url });
}

export async function revealFile(path) {
  if (!inTauri) return;
  if (T.opener?.revealItemInDir) return T.opener.revealItemInDir(path);
  try {
    return await T.core.invoke('plugin:opener|reveal_item_in_dir', { paths: [path] });
  } catch {
    return T.core.invoke('plugin:opener|reveal_item_in_dir', { path });
  }
}
