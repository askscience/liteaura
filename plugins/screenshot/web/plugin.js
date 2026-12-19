import {
  toolButton, toolbar, emptyState, toast, confirmDialog, paneStack,
  menuSurface, menuItem, placePopover, icon, element as h, pullRefresh,
} from '../../ui/index.js';
import { apiFetch } from '../../js/api.js';
import { t, getLocale } from '../../js/i18n.js';
import { openContextMenu } from '../../js/contextMenu.js';
import {
  PLUGIN, ensureStylesheet, getStatus, takeScreenshot, copyShot, saveShot, openInImage,
} from './capture.js';
import { createEditor } from './editor.js';
import { DELAYS } from './shapes.js';

/**
 * screenshot/plugin.js — the Screenshot window.
 *
 * Two panes in a pane stack: the history of recent shots (the floor) and
 * the editor. Wide they sit side by side; narrow or on a phone the list
 * fills the window and the editor slides in over it with the shared Back.
 *
 *   bar     capture: whole screen, a region, a window, and the delay
 *           (off, 3, 5, 10 s). The same bar on a phone, folded into
 *           its More menu when it does not fit.
 *   list    the shots, newest first (no page title):
 *           thumbnail, time, size, what was captured, saved or not.
 *   editor  its bar (copy, save, open in Image, delete), the drawing tools
 *           (editor.js) and the canvas.
 *
 * Edits save themselves (debounced PUT of the annotation list and crop);
 * Copy, Save and Open flush first. The window never appears in its own
 * shots: capture.js hides it while the screen is read. A shot taken from
 * this window opens in the editor; one taken with Print Screen elsewhere
 * only joins the list (its notification has Edit).
 *
 * AI wiring: `screenshot_*` outcomes arrive via `agent:actions`; the list
 * reloads and the shot the assistant changed is reloaded in the editor.
 */

const tr = (key, params, fallback) => t(`plugin.screenshot.${key}`, params, fallback);
const enc = encodeURIComponent;
const SAVE_DELAY = 500;
const DELAY_KEY = 'screenshot.delay';

let tileEl = null;
let bodyEl = null;
let listPane = null;
let listScroll = null;
let rowsEl = null;
let editorPane = null;
let editorMeta = null;
let editorEmpty = null;
let nav = null;
let editor = null;
let releasePull = null;
let delayBtns = [];
let delayMenu = null;
let actionBtns = [];

let shots = [];
let status = null;
let current = null;
let delay = readDelay();
let saveTimer = 0;
let pending = null;
let saving = null;
let loadSeq = 0;

function readDelay() {
  try {
    const v = Number(localStorage.getItem(DELAY_KEY));
    return DELAYS.includes(v) ? v : 0;
  } catch (_) { return 0; }
}

/* ── API ────────────────────────────────────────────────────── */

async function loadList() {
  try {
    const [r, s] = await Promise.all([apiFetch('/api/screenshot/shots'), getStatus(true)]);
    shots = r?.data?.shots || [];
    status = s;
  } catch (_) {
    shots = [];
  }
  renderList();
}

function queueSave(state) {
  if (!current) return;
  pending = { id: current.id, items: state.items, crop: state.crop };
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => void flush(), SAVE_DELAY);
}

/** Write a pending edit now. */
async function flush() {
  clearTimeout(saveTimer);
  editor?.flushText();
  if (saving) await saving.catch(() => {});
  const p = pending;
  if (!p) return;
  pending = null;
  saving = apiFetch(`/api/screenshot/shots/${enc(p.id)}`, { method: 'PUT', body: JSON.stringify({ items: p.items, crop: p.crop }) })
    .then((r) => {
      const shot = r?.data;
      if (!shot) return;
      const i = shots.findIndex((s) => s.id === shot.id);
      if (i >= 0) shots[i] = shot;
      if (current?.id === shot.id) { current = shot; paintMeta(); }
      updateRow(shot);
    })
    .catch((err) => toast(err?.message || tr('error.saveEdit', null, 'Could not save the changes'), { type: 'error' }))
    .finally(() => { saving = null; });
  await saving;
}

/* ── List ───────────────────────────────────────────────────── */

function timeLabel(iso) {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const now = new Date();
  const sameDay = d.toDateString() === now.toDateString();
  const loc = getLocale?.() || undefined;
  return sameDay
    ? d.toLocaleTimeString(loc, { hour: '2-digit', minute: '2-digit' })
    : d.toLocaleString(loc, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
}

const MODE_ICON = { full: 'ui/monitor', region: 'ui/marquee-rect', window: 'ui/window' };
function modeLabel(s) {
  if (s.mode === 'window') return s.source || tr('mode.window', null, 'Window');
  if (s.mode === 'region') return tr('mode.region', null, 'Region');
  return tr('mode.full', null, 'Whole screen');
}

function buildRow(s) {
  const row = h('button', 'shot-row');
  row.type = 'button';
  row.dataset.id = s.id;
  row.setAttribute('role', 'listitem');
  const thumb = h('img', 'shot-row-thumb');
  thumb.alt = '';
  thumb.loading = 'lazy';
  thumb.src = s.thumb_url;
  const text = h('span', 'shot-row-text');
  const title = h('span', 'shot-row-title');
  title.append(icon(MODE_ICON[s.mode] || 'ui/image', { size: 14 }), h('span', 'shot-row-mode', modeLabel(s)));
  const meta = h('span', 'shot-row-meta', `${timeLabel(s.created_at)} · ${s.output_width} × ${s.output_height}`);
  text.append(title, meta);
  if (s.saved) {
    const saved = h('span', 'shot-row-saved');
    saved.title = tr('list.saved', null, 'Saved');
    saved.setAttribute('aria-label', tr('list.saved', null, 'Saved'));
    saved.appendChild(icon('ui/check', { size: 14 }));
    text.appendChild(saved);
  }
  row.append(thumb, text);
  row.classList.toggle('is-current', current?.id === s.id);
  row.addEventListener('click', () => void openShot(s.id));
  row.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    e.stopPropagation();
    openContextMenu(shotMenu(s), e.clientX, e.clientY);
  });
  return row;
}

function updateRow(s) {
  const old = rowsEl?.querySelector(`.shot-row[data-id="${CSS.escape(s.id)}"]`);
  if (old) old.replaceWith(buildRow(s));
}

function renderList() {
  if (!rowsEl) return;
  rowsEl.replaceChildren();
  const supported = status?.supported !== false;
  for (const b of actionBtns) b.disabled = !supported || !!status?.remote;
  if (!shots.length) {
    rowsEl.appendChild(emptyState(supported
      ? { icon: 'ui/image', title: tr('empty.title', null, 'No screenshots yet'), body: tr('empty.body', null, 'Press Print Screen, or use the buttons above.') }
      : { icon: 'ui/warning', title: tr('error.unsupported', null, 'There is no screen to capture'), body: tr('empty.unsupported', null, 'There is no screen to capture here. The history still works.') }));
    return;
  }
  if (!supported) {
    const note = h('p', 'shot-note', tr('error.unsupported', null, 'There is no screen to capture'));
    rowsEl.appendChild(note);
  }
  for (const s of shots) rowsEl.appendChild(buildRow(s));
}

function shotMenu(s) {
  return [
    { type: 'item', label: tr('action.edit', null, 'Edit'), icon: 'ui/pencil', onClick: () => void openShot(s.id) },
    { type: 'item', label: tr('action.copy', null, 'Copy'), icon: 'ui/copy', onClick: () => void doCopy(s) },
    { type: 'item', label: tr('action.save', null, 'Save'), icon: 'ui/save', onClick: () => void doSave(s) },
    { type: 'item', label: tr('action.openImage', null, 'Open in Image'), icon: 'apps/image', onClick: () => void doOpenImage(s) },
    { type: 'separator' },
    { type: 'item', label: tr('action.delete', null, 'Delete'), icon: 'ui/trash', danger: true, onClick: () => void doDelete(s) },
  ];
}

/* ── Editor ─────────────────────────────────────────────────── */

function loadImage(url) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.decoding = 'async';
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error(tr('error.load', null, 'Could not load the screenshot')));
    img.src = url;
  });
}

async function openShot(id, { show = true } = {}) {
  const seq = ++loadSeq;
  await flush();
  let shot = shots.find((s) => s.id === id);
  try {
    const r = await apiFetch(`/api/screenshot/shots/${enc(id)}`);
    shot = r?.data || shot;
  } catch (_) { /* use the list's copy */ }
  if (!shot || seq !== loadSeq || !tileEl) return;
  try {
    const img = await loadImage(`${shot.image_url}?v=${enc(shot.width)}x${enc(shot.height)}`);
    if (seq !== loadSeq || !tileEl) return;
    current = shot;
    editor.load(shot, img);
  } catch (err) {
    toast(err.message, { type: 'error' });
    return;
  }
  editorEmpty.hidden = true;
  editor.stage.hidden = false;
  paintMeta();
  rowsEl?.querySelectorAll('.shot-row').forEach((r) => r.classList.toggle('is-current', r.dataset.id === id));
  if (show) nav?.show('editor');
}

function closeEditor() {
  current = null;
  editor?.clear();
  if (editorEmpty) editorEmpty.hidden = false;
  if (editor) editor.stage.hidden = true;
  paintMeta();
}

function paintMeta() {
  if (!editorMeta) return;
  editorMeta.textContent = current ? `${modeLabel(current)} · ${current.output_width} × ${current.output_height}` : '';
  for (const b of editorPane?.querySelectorAll('.shot-file-action') || []) b.disabled = !current;
}

async function doCopy(s = current) {
  if (!s) return;
  if (s.id === current?.id) await flush();
  await copyShot(s.id);
}

async function doSave(s = current) {
  if (!s) return;
  if (s.id === current?.id) await flush();
  try {
    const data = await saveShot(s.id);
    if (data?.shot) {
      const i = shots.findIndex((x) => x.id === s.id);
      if (i >= 0) shots[i] = data.shot;
      if (current?.id === s.id) current = data.shot;
      updateRow(data.shot);
    }
  } catch (err) {
    toast(err?.message || tr('error.save', null, 'Could not save the screenshot'), { type: 'error' });
  }
}

async function doOpenImage(s = current) {
  if (!s) return;
  if (s.id === current?.id) await flush();
  try {
    await openInImage(s.id);
    await loadList();
  } catch (err) {
    toast(err?.message || tr('error.save', null, 'Could not save the screenshot'), { type: 'error' });
  }
}

async function doDelete(s = current) {
  if (!s) return;
  const ask = s.saved
    ? tr('confirm.deleteSaved', null, 'Delete this screenshot from the history? The saved file stays.')
    : tr('confirm.delete', null, 'Delete this screenshot?');
  if (!await confirmDialog(ask)) return;
  if (pending?.id === s.id) { pending = null; clearTimeout(saveTimer); }
  try {
    await apiFetch(`/api/screenshot/shots/${enc(s.id)}`, { method: 'DELETE' });
  } catch (err) {
    toast(err?.message || tr('error.delete', null, 'Could not delete the screenshot'), { type: 'error' });
    return;
  }
  if (current?.id === s.id) {
    closeEditor();
    if (nav?.isStacked()) nav.back();
  }
  await loadList();
}

/* ── Capture ────────────────────────────────────────────────── */

async function capture(mode) {
  closeDelayMenu();
  await flush();
  const shot = await takeScreenshot({ mode, delay, pick: mode === 'window', quiet: true });
  if (!shot || !tileEl) return;
  toast(tr('toast.taken', null, 'Screenshot taken'), { type: 'success', duration: 2000 });
  await loadList();
  await openShot(shot.id);
}

function delayLabel(v) {
  return v ? tr('delay.seconds', { count: v }, `${v} s`) : tr('delay.off', null, 'No delay');
}

function paintDelay() {
  const label = `${tr('delay.label', null, 'Delay')}: ${delayLabel(delay)}`;
  for (const b of delayBtns) {
    b.title = label;
    b.setAttribute('aria-label', label);
    b.dataset.delay = delay ? String(delay) : '';
    b.classList.toggle('is-active', !!delay);
  }
}

function closeDelayMenu() {
  delayMenu?.remove();
  delayMenu = null;
  document.removeEventListener('pointerdown', onDelayOutside, true);
}

function onDelayOutside(e) {
  if (delayMenu && !delayMenu.contains(e.target) && !e.target.closest?.('.shot-delay-btn')) closeDelayMenu();
}

function openDelayMenu(anchor) {
  if (delayMenu) { closeDelayMenu(); return; }
  delayMenu = menuSurface({ className: 'shot-delay-menu', onEscape: closeDelayMenu });
  for (const v of DELAYS) {
    const item = menuItem({
      label: delayLabel(v),
      onClick: () => {
        delay = v;
        try { localStorage.setItem(DELAY_KEY, String(v)); } catch (_) { /* private mode */ }
        paintDelay();
        closeDelayMenu();
      },
    });
    item.setAttribute('aria-checked', String(v === delay));
    item.classList.toggle('is-active', v === delay);
    delayMenu.appendChild(item);
  }
  document.body.appendChild(delayMenu);
  delayMenu.classList.remove('hidden');
  placePopover(delayMenu, anchor);
  delayMenu.focusFirst?.();
  document.addEventListener('pointerdown', onDelayOutside, true);
}

function captureButtons() {
  const full = toolButton('ui/monitor', tr('capture.full', null, 'Capture the whole screen'), () => void capture('full'));
  const region = toolButton('ui/marquee-rect', tr('capture.region', null, 'Capture a region'), () => void capture('region'));
  const win = toolButton('ui/window', tr('capture.window', null, 'Capture a window'), () => void capture('window'));
  const d = toolButton('ui/history', tr('delay.label', null, 'Delay'), (e) => openDelayMenu(e.currentTarget), { className: 'shot-delay-btn' });
  d.setAttribute('aria-haspopup', 'menu');
  return [full, region, win, d];
}

/* ── Tile ───────────────────────────────────────────────────── */

function buildListPane() {
  listPane = h('div', 'shot-list');
  listScroll = h('div', 'shot-list-scroll');
  listPane.appendChild(listScroll);
  rowsEl = h('div', 'shot-rows');
  rowsEl.setAttribute('role', 'list');
  listScroll.appendChild(rowsEl);
  releasePull = pullRefresh(listScroll, () => loadList());
  return listPane;
}

function buildEditorPane() {
  editorPane = h('div', 'shot-editor');
  editor = createEditor({ onChange: queueSave });
  editorMeta = h('span', 'shot-editor-meta');
  editorMeta.setAttribute('role', 'status');
  const fileBtns = [
    toolButton('ui/copy', tr('action.copy', null, 'Copy'), () => void doCopy()),
    toolButton('ui/save', tr('action.save', null, 'Save'), () => void doSave()),
    toolButton('apps/image', tr('action.openImage', null, 'Open in Image'), () => void doOpenImage()),
    toolButton('ui/trash', tr('action.delete', null, 'Delete'), () => void doDelete(), { danger: true }),
  ];
  fileBtns.forEach((b) => b.classList.add('shot-file-action'));
  const bar = toolbar([editorMeta, h('span', 'shot-spacer'), ...fileBtns], {
    className: 'shot-editor-bar',
    label: tr('editor.actions', null, 'Screenshot actions'),
  });
  bar.dataset.paneBar = '';
  editorEmpty = emptyState({ icon: 'ui/crop', title: tr('editor.empty', null, 'Choose a screenshot to edit') });
  editorEmpty.classList.add('shot-editor-empty');
  editor.stage.hidden = true;
  editorPane.append(bar, editor.tools, editor.stage, editorEmpty);
  return editorPane;
}

/** Create the Screenshot window. */
export function mountScreenshotTile() {
  if (tileEl) return tileEl;
  ensureStylesheet();

  tileEl = document.createElement('section');
  tileEl.className = 'tile screenshot-tile';
  tileEl.dataset.plugin = PLUGIN;

  const bar = h('div', 'shot-bar');
  bar.dataset.windowBar = '';
  const top = captureButtons();
  bar.append(...top);
  tileEl.appendChild(bar);

  bodyEl = h('div', 'shot-body');
  bodyEl.append(buildListPane(), buildEditorPane());
  tileEl.appendChild(bodyEl);

  nav = paneStack(bodyEl, {
    panes: [
      { id: 'list', el: listPane },
      { id: 'editor', el: editorPane },
    ],
    onChange: ({ id, stacked }) => {
      if (stacked && id === 'list') void flush();
    },
  });

  delayBtns = [top[3]];
  actionBtns = top.slice(0, 3);

  paintDelay();
  paintMeta();
  void loadList().then(() => {
    const want = window.__screenshotOpen;
    if (want && Date.now() - want.ts < 15000) {
      window.__screenshotOpen = null;
      void openShot(want.id);
    }
  });
  document.addEventListener('visibilitychange', onHide);
  return tileEl;
}

function onHide() {
  if (document.visibilityState === 'hidden') void flush();
}

/** Deactivated: save what is pending and drop the window. */
export function unmountScreenshotTile() {
  void flush();
  closeDelayMenu();
  document.removeEventListener('visibilitychange', onHide);
  releasePull?.();
  releasePull = null;
  editor?.destroy();
  nav?.destroy();
  tileEl?.remove();
  tileEl = bodyEl = listPane = listScroll = rowsEl = editorPane = editorMeta = editorEmpty = null;
  nav = editor = null;
  delayBtns = [];
  actionBtns = [];
  current = null;
}

export function getScreenshotTileElement() {
  return tileEl;
}

/* ── Events ─────────────────────────────────────────────────── */

async function onAgentActions(e) {
  const actions = (e.detail || []).filter((a) => /^screenshot_/.test(a?.action || '') && a?.result !== 'error');
  if (!actions.length || !tileEl) return;
  const last = actions[actions.length - 1];
  await loadList();
  const id = last.data?.shot_id;
  if (last.action === 'screenshot_delete' && id && current?.id === id) { closeEditor(); return; }
  if (id && current?.id === id && ['screenshot_annotate', 'screenshot_save'].includes(last.action)) {
    if (pending) toast(tr('toast.changedByAssistant', null, 'The assistant changed this screenshot'), { type: 'info' });
    pending = null;
    await openShot(id, { show: false });
  } else if (id && last.action === 'screenshot_annotate') {
    await openShot(id);
  }
}

let wired = false;
export function wireScreenshotEvents() {
  if (wired) return;
  wired = true;
  window.addEventListener('agent:actions', (e) => void onAgentActions(e));
  window.addEventListener('screenshot:taken', () => { if (tileEl) void loadList(); });
  window.addEventListener('screenshot:open', (e) => {
    const id = e.detail?.id;
    if (!id || !tileEl) return;
    window.__screenshotOpen = null;
    void loadList().then(() => openShot(id));
  });
  window.addEventListener('beforeunload', () => { if (pending) void flush(); });
}

/** Entries core splices into this window's right-click menu. */
export function screenshotContextMenu() {
  const off = status?.supported === false;
  return [
    { type: 'item', label: tr('capture.full', null, 'Capture the whole screen'), icon: 'ui/monitor', disabled: off, onClick: () => void capture('full') },
    { type: 'item', label: tr('capture.region', null, 'Capture a region'), icon: 'ui/marquee-rect', disabled: off, onClick: () => void capture('region') },
    { type: 'item', label: tr('capture.window', null, 'Capture a window'), icon: 'ui/window', disabled: off, onClick: () => void capture('window') },
    { type: 'separator' },
    { type: 'item', label: tr('action.refresh', null, 'Refresh'), icon: 'ui/refresh', onClick: () => void loadList() },
  ];
}

export default {
  name: PLUGIN,
  icon: 'ui/image',
  mount: mountScreenshotTile,
  unmount: unmountScreenshotTile,
  getElement: getScreenshotTileElement,
  wireEvents: wireScreenshotEvents,
  contextMenu: screenshotContextMenu,
};
