/**
 * screenshot/capture.js: taking a screenshot, shared by the top-bar module
 * (hud.js: Print Screen keys, the assistant's confirmed requests) and the
 * window (plugin.js: the capture buttons).
 *
 *   full    one grab of the whole X screen.
 *   region  the whole screen is grabbed first and shown frozen over the
 *           desktop; the user drags a rectangle on it and the shot is cut
 *           down to it (POST /shots/:id/region). Esc or a click without a
 *           drag cancels and the frozen shot is dropped.
 *   window  one LiteAura window: the focused one (Alt+Print), the one the
 *           assistant named, or the one the user clicks. It is raised first,
 *           then its rectangle is grabbed (native views such as a Browser
 *           page are part of the X image).
 *
 * A delay counts down in a small badge first. The Screenshot window hides
 * itself while the screen is read so it never appears in its own shots.
 * After a capture a notification shows the thumbnail with Edit and Copy.
 */

import { element as h, notify, toast, toolButton } from '../../ui/index.js';
import { apiFetch } from '../../js/api.js';
import { t } from '../../js/i18n.js';
import { activatePlugin, openPluginWindow } from '../../js/tiles.js';
import { focusWindow, getFocus } from '../../js/desktop/workspaces.js';
import { openWithPlugin } from '../../js/files.js';
import { boxFrom, toScreenRect, matchWindow } from './shapes.js';

export const PLUGIN = 'screenshot';
const tr = (key, params, fallback) => t(`plugin.screenshot.${key}`, params, fallback);

/** Load the plugin's stylesheet (the overlay and badge live outside the window). */
export function ensureStylesheet() {
  const id = 'screenshot-plugin-css';
  if (document.getElementById(id)) return;
  const link = document.createElement('link');
  link.id = id;
  link.rel = 'stylesheet';
  link.href = '/plugins/screenshot/plugin.css';
  document.head.appendChild(link);
}

let statusCache = null;
let statusAt = 0;

/** `/api/screenshot/status`, cached for a few seconds. */
export async function getStatus(force = false) {
  if (!force && statusCache && Date.now() - statusAt < 5000) return statusCache;
  try {
    const r = await apiFetch('/api/screenshot/status', { authRedirect: false });
    statusCache = r?.data || null;
    statusAt = Date.now();
  } catch (_) {
    statusCache = null;
  }
  return statusCache;
}

const frame = () => new Promise((r) => requestAnimationFrame(() => r()));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/* ── Windows ────────────────────────────────────────────────── */

function tileTitle(tile) {
  const title = tile?.querySelector('.tile-header-title')?.textContent?.trim();
  const name = tile?.dataset.plugin || '';
  return title || (name ? name.charAt(0).toUpperCase() + name.slice(1) : '');
}

/** The open windows: `{ name, title, tile }`. */
export function openWindows() {
  return [...document.querySelectorAll('section.tile[data-plugin]')]
    .filter((tile) => !tile.classList.contains('hidden') && tile.getClientRects().length)
    .map((tile) => ({ name: tile.dataset.plugin, title: tileTitle(tile), tile }));
}

function overlay(cls) {
  ensureStylesheet();
  const o = h('div', `shot-overlay ${cls}`);
  document.body.appendChild(o);
  return o;
}

/** Resolve with the window the user clicks, or null (Escape, right click). */
export function pickWindow() {
  return new Promise((resolve) => {
    const o = overlay('shot-overlay--pick');
    const hint = h('div', 'shot-hint', tr('pick.window', null, 'Click a window · Esc to cancel'));
    const box = h('div', 'shot-pick-box');
    const label = h('span', 'shot-pick-label');
    box.appendChild(label);
    box.hidden = true;
    o.append(box, hint);
    const under = (x, y) => {
      o.style.pointerEvents = 'none';
      const tile = document.elementFromPoint(x, y)?.closest?.('section.tile[data-plugin]');
      o.style.pointerEvents = '';
      return tile && tile.getClientRects().length ? tile : null;
    };
    o.addEventListener('pointermove', (e) => {
      const tile = under(e.clientX, e.clientY);
      if (!tile) { box.hidden = true; return; }
      const r = tile.getBoundingClientRect();
      box.hidden = false;
      Object.assign(box.style, { left: `${r.left}px`, top: `${r.top}px`, width: `${r.width}px`, height: `${r.height}px` });
      label.textContent = tileTitle(tile);
    });
    const done = (tile) => {
      o.remove();
      window.removeEventListener('keydown', key, true);
      resolve(tile);
    };
    const key = (e) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); done(null); } };
    o.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      done(e.button === 0 ? under(e.clientX, e.clientY) : null);
    });
    o.addEventListener('contextmenu', (e) => e.preventDefault());
    window.addEventListener('keydown', key, true);
  });
}

/* ── Delay ──────────────────────────────────────────────────── */

/** Count down `seconds` in a badge; resolves false when cancelled (Esc, click). */
function countdown(seconds) {
  if (!seconds) return Promise.resolve(true);
  ensureStylesheet();
  return new Promise((resolve) => {
    const badge = h('div', 'shot-countdown');
    badge.setAttribute('role', 'status');
    badge.title = tr('delay.cancel', null, 'Click to cancel');
    document.body.appendChild(badge);
    let left = seconds;
    let timer = 0;
    const paint = () => { badge.textContent = String(left); };
    const finish = (ok) => {
      clearTimeout(timer);
      window.removeEventListener('keydown', key, true);
      badge.remove();
      resolve(ok);
    };
    const key = (e) => { if (e.key === 'Escape') { e.preventDefault(); finish(false); } };
    const tick = () => {
      left -= 1;
      if (left <= 0) { finish(true); return; }
      paint();
      timer = setTimeout(tick, 1000);
    };
    badge.addEventListener('click', () => finish(false));
    window.addEventListener('keydown', key, true);
    paint();
    timer = setTimeout(tick, 1000);
  });
}

/* ── Region over the frozen screen ──────────────────────────── */

/**
 * Show `shot` (the whole screen) frozen over the desktop and let the user
 * drag a rectangle. Resolves with the rectangle in shot pixels, or null.
 */
function chooseRegion(shot) {
  return new Promise((resolve) => {
    const o = overlay('shot-overlay--region');
    const dpr = window.devicePixelRatio || 1;
    const img = h('img', 'shot-freeze');
    img.alt = '';
    img.draggable = false;
    img.src = shot.image_url;
    // The picture is the whole screen; the page sits at screenX/screenY.
    Object.assign(img.style, {
      left: `${-(window.screenX || 0)}px`,
      top: `${-(window.screenY || 0)}px`,
      width: `${shot.width / dpr}px`,
      height: `${shot.height / dpr}px`,
    });
    const shade = h('div', 'shot-shade');
    const box = h('div', 'shot-region-box');
    const size = h('span', 'shot-pick-label');
    box.appendChild(size);
    box.hidden = true;
    const hint = h('div', 'shot-hint', tr('pick.region', null, 'Drag to select an area · Esc to cancel'));
    const cancel = toolButton('ui/close', tr('action.cancel', null, 'Cancel'), () => done(null));
    cancel.classList.add('shot-region-cancel');
    o.append(img, shade, box, hint, cancel);
    let drag = null;
    let rect = null;
    const paint = () => {
      if (!rect || rect.w < 2 || rect.h < 2) { box.hidden = true; shade.hidden = false; return; }
      box.hidden = false;
      shade.hidden = true;
      Object.assign(box.style, { left: `${rect.x}px`, top: `${rect.y}px`, width: `${rect.w}px`, height: `${rect.h}px` });
      const s = toScreenRect({ left: rect.x, top: rect.y, width: rect.w, height: rect.h }, window);
      size.textContent = `${s.w} × ${s.h}`;
    };
    o.addEventListener('pointerdown', (e) => {
      if (e.target.closest('.shot-region-cancel')) return;
      e.preventDefault();
      if (e.button !== 0) { done(null); return; }
      o.setPointerCapture?.(e.pointerId);
      drag = { x: e.clientX, y: e.clientY };
      rect = { x: e.clientX, y: e.clientY, w: 0, h: 0 };
      hint.hidden = true;
      paint();
    });
    o.addEventListener('pointermove', (e) => {
      if (!drag) return;
      rect = boxFrom(drag.x, drag.y, e.clientX, e.clientY);
      paint();
    });
    o.addEventListener('pointerup', () => {
      if (!drag) return;
      drag = null;
      if (!rect || rect.w < 6 || rect.h < 6) { rect = null; hint.hidden = false; paint(); return; }
      done(toScreenRect({ left: rect.x, top: rect.y, width: rect.w, height: rect.h }, window));
    });
    o.addEventListener('contextmenu', (e) => { e.preventDefault(); done(null); });
    const key = (e) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); done(null); } };
    window.addEventListener('keydown', key, true);
    function done(r) {
      window.removeEventListener('keydown', key, true);
      o.remove();
      resolve(r);
    }
  });
}

/* ── Taking a shot ──────────────────────────────────────────── */

let busy = false;

/**
 * Take a screenshot.
 *   mode        'full' | 'region' | 'window'
 *   delay       seconds (0, 3, 5, 10)
 *   window      a window's title or plugin name (mode 'window'); otherwise
 *               `pick` lets the user click one, else the focused one
 *   byAssistant the assistant asked (the user confirmed)
 *   quiet       no notification afterwards
 * Resolves with the new shot, or null (cancelled, unsupported, failed).
 */
export async function takeScreenshot({ mode = 'full', delay = 0, window: wanted = '', pick = false, byAssistant = false, quiet = false } = {}) {
  if (busy) return null;
  busy = true;
  const hidden = [];
  try {
    const status = await getStatus();
    if (!status) { toast(tr('error.server', null, 'The Screenshot service is not answering'), { type: 'error' }); return null; }
    if (!status.supported) { toast(tr('error.unsupported', null, 'There is no screen to capture'), { type: 'error' }); return null; }
    if (status.remote) { toast(tr('error.remote', null, 'Screenshots can only be taken on the machine itself'), { type: 'error' }); return null; }

    let target = null;
    if (mode === 'window') {
      if (wanted) {
        target = matchWindow(openWindows(), wanted)?.tile || null;
        if (!target) { toast(tr('error.noWindow', { name: wanted }, `No open window called ${wanted}`), { type: 'error' }); return null; }
      } else if (pick) {
        target = await pickWindow();
        if (!target) return null;
      } else {
        const name = getFocus();
        target = name ? document.querySelector(`section.tile[data-plugin="${CSS.escape(name)}"]`) : null;
        if (!target || target.classList.contains('hidden')) {
          target = await pickWindow();
          if (!target) return null;
        }
      }
    }

    if (!await countdown(delay)) return null;

    // The Screenshot window never appears in its own shots (unless it is the
    // window being captured), nor do this plugin's own badges.
    for (const el of document.querySelectorAll('section.tile[data-plugin="screenshot"], .shot-countdown')) {
      if (el === target) continue;
      hidden.push([el, el.style.visibility]);
      el.style.visibility = 'hidden';
    }
    let rect = null;
    let title = '';
    if (target) {
      focusWindow(target.dataset.plugin);
      await frame();
      await frame();
      rect = toScreenRect(target.getBoundingClientRect(), window);
      title = tileTitle(target);
    }
    await frame();
    await frame();
    await sleep(60);

    const body = { mode, rect, title, by_assistant: byAssistant };
    let res = await apiFetch('/api/screenshot/capture', { method: 'POST', body: JSON.stringify(body) });
    for (const [el, v] of hidden.splice(0)) el.style.visibility = v;
    let shot = res?.data;
    if (!shot) return null;

    if (mode === 'region') {
      const r = await chooseRegion(shot);
      if (!r) {
        await apiFetch(`/api/screenshot/shots/${encodeURIComponent(shot.id)}`, { method: 'DELETE' }).catch(() => {});
        return null;
      }
      res = await apiFetch(`/api/screenshot/shots/${encodeURIComponent(shot.id)}/region`, { method: 'POST', body: JSON.stringify(r) });
      shot = res?.data;
      if (!shot) return null;
    }

    window.dispatchEvent(new CustomEvent('screenshot:taken', { detail: { shot } }));
    if (!quiet) announce(shot);
    return shot;
  } catch (err) {
    toast(err?.message || tr('error.capture', null, 'The screenshot failed'), { type: 'error' });
    return null;
  } finally {
    for (const [el, v] of hidden) el.style.visibility = v;
    busy = false;
  }
}

/** The notification after a capture: thumbnail, size, Edit and Copy. */
export function announce(shot) {
  ensureStylesheet();
  const img = h('img', 'shot-toast-thumb');
  img.alt = '';
  img.src = shot.thumb_url;
  notify({
    app: tr('meta.name', null, 'Screenshot'),
    title: tr('toast.taken', null, 'Screenshot taken'),
    body: `${shot.output_width} × ${shot.output_height}`,
    icon: img,
    timeout: 6000,
    plugin: 'screenshot',
    action: `screenshot:edit:${shot.id}`,
    actions: [
      { action: `screenshot:edit:${shot.id}`, label: tr('action.edit', null, 'Edit') },
      { action: `screenshot:copy:${shot.id}`, label: tr('action.copy', null, 'Copy') },
    ],
  });
}

/* ── After a capture ────────────────────────────────────────── */

/** Open the Screenshot window on a shot's editor. */
export async function openInWindow(id) {
  window.__screenshotOpen = { id, ts: Date.now() };
  if (!await openPluginWindow(PLUGIN, { focus: true })) {
    await activatePlugin(PLUGIN);
    await openPluginWindow(PLUGIN, { focus: true });
  }
  window.dispatchEvent(new CustomEvent('screenshot:open', { detail: { id } }));
}

async function fetchShot(id) {
  const r = await apiFetch(`/api/screenshot/shots/${encodeURIComponent(id)}`);
  return r?.data;
}

/**
 * Copy the edited picture: on the machine through the server (xclip on the X
 * clipboard), otherwise (a remote client, no xclip) through the browser's
 * Clipboard API. Returns true when copied.
 */
export async function copyShot(shotOrId) {
  const shot = typeof shotOrId === 'string' ? await fetchShot(shotOrId) : shotOrId;
  if (!shot) return false;
  const status = await getStatus();
  if (status && !status.remote && status.clipboard) {
    try {
      await apiFetch(`/api/screenshot/shots/${encodeURIComponent(shot.id)}/copy`, { method: 'POST', body: '{}' });
      toast(tr('toast.copied', null, 'Copied to the clipboard'), { type: 'success' });
      return true;
    } catch (_) { /* try the browser below */ }
  }
  try {
    const blob = await apiFetch(shot.render_url, { responseType: 'blob' });
    // eslint-disable-next-line no-undef
    await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
    toast(tr('toast.copied', null, 'Copied to the clipboard'), { type: 'success' });
    return true;
  } catch (_) {
    toast(tr('error.copy', null, 'Could not copy the picture'), { type: 'error' });
    return false;
  }
}

/** Save into ~/Pictures/Screenshots (or `folder`). Returns the save result. */
export async function saveShot(id, { folder, name, silent = false } = {}) {
  const r = await apiFetch(`/api/screenshot/shots/${encodeURIComponent(id)}/save`, {
    method: 'POST',
    body: JSON.stringify({ folder, name }),
  });
  const data = r?.data;
  if (data && !silent) {
    toast(tr('toast.saved', { path: data.home_path || data.path }, `Saved as ${data.home_path || data.path}`), { type: 'success' });
  }
  return data;
}

/** Open the edited picture in the Image app (saved first when needed). */
export async function openInImage(shotOrId) {
  let shot = typeof shotOrId === 'string' ? await fetchShot(shotOrId) : shotOrId;
  if (!shot) return false;
  let path = shot.home_path;
  let name = path ? path.split('/').pop() : '';
  if (!shot.saved || !path) {
    const saved = await saveShot(shot.id, { silent: true });
    path = saved?.home_path;
    name = saved?.name;
    shot = saved?.shot || shot;
  }
  if (!path) { toast(tr('error.save', null, 'Could not save the screenshot'), { type: 'error' }); return false; }
  const ok = await openWithPlugin({ plugin: 'image', path, name });
  if (!ok) toast(tr('error.noImage', null, 'The Image app is not installed'), { type: 'error' });
  return ok;
}
