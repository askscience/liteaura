/**
 * widgetHost.js — desktop widgets: the layer under the windows, the phone
 * home's block, edit mode (move, resize within each widget's sizes, remove,
 * settings), the widget panel to add them, and saving where they sit.
 *
 * A plugin offers widgets with `web/widgets.json` (listed by GET /api/plugins
 * as `widgets`) and draws them in `web/widget.js`, loaded only once one of
 * them is placed:
 *
 *   export default {
 *     'now-playing': {
 *       mount(el, ctx) {            // el: the card's body (.ui-widget)
 *         …
 *         return { resize(size) {}, unmount() {} };
 *       },
 *       settings(ctx) { return [{ label, checked, onClick }]; },   // optional
 *     },
 *   };
 *
 * ctx: { plugin, widget, size: {w,h}, config, setConfig(patch), open(args),
 *        visible(), onVisible(cb) → off }. The controller mount() returns
 *        may have config(next), called after each setConfig.
 * Widgets poll only while visible (not covered by windows, page shown).
 * The layout rules are pure and tested: widgets/widgetGrid.js.
 * See docs/core/widgets.md.
 */
import { icon } from '../../ui/icon.js';
import { refreshPluginCatalog } from '../activePlugins.js';
import { loadPluginCatalog, t } from '../i18n.js';
import { openPluginWith } from '../pluginNotify.js';
import { openContextMenu } from '../contextMenu.js';
import { getWidgetStore, setWidgetStore } from '../preferences.js';
import { activeWorkspaceIndex, getLayout, getWorkspacesList, hasFullscreenWindow, workspaceCount, workspacesEnabled } from '../desktop.js';
import { CORE_WIDGETS } from './coreWidgets.js';
import {
  allowedSizes, arrange, cellsIn, defaultSize, firstFree, fits, itemsIn, maxSize, nearestSize,
  sizeText, slotFor, withItems, withMode,
} from './widgetGrid.js';

const CELL = 92;
const GAP = 14;
const PHONE_COLS = 4;
const PHONE_GAP = 12;

let started = false;
let store = null;
let editing = false;
let layer = null;        // desktop layer (in #app, under the windows)
let deskGrid = null;
let phoneBlock = null;   // the phone home's block (launcher.js places it)
let phoneGrid = null;
let bar = null;          // edit bar
let panel = null;        // widget panel
let panelQuery = '';
let panelCategory = '';
let defs = new Map();    // "plugin/id" → { plugin, id, def, name, description, icon, category, digest }
const modules = new Map(); // plugin → { digest, promise }
const mounted = new Map(); // item id → { el, body, ctrl, key, size, listeners:Set }
let lastVisible = null;
let renderQueued = false;

const isPhone = () => document.documentElement.dataset.phone === '1';
const keyOf = (plugin, id) => `${plugin}/${id}`;
const uid = () => `w${Date.now().toString(36)}${Math.random().toString(36).slice(2, 7)}`;

/* ── Where the widgets go ───────────────────────────────────── */

function currentSlot() {
  return slotFor(store, { phone: isPhone(), workspace: activeWorkspaceIndex() + 1 });
}

function currentGrid() {
  return isPhone() ? phoneGrid : deskGrid;
}

function geometry() {
  if (isPhone()) {
    const width = phoneBlock?.clientWidth || 360;
    const cell = Math.max(56, Math.floor((width - PHONE_GAP * (PHONE_COLS - 1)) / PHONE_COLS));
    return { cols: PHONE_COLS, rows: Infinity, cell, gap: PHONE_GAP };
  }
  const rect = layer?.getBoundingClientRect();
  const cols = cellsIn(rect?.width || 1200, CELL, GAP);
  const rows = cellsIn(rect?.height || 700, CELL, GAP);
  return { cols, rows, cell: CELL, gap: GAP };
}

/** The desktop is covered when the workspace on screen holds a window. */
/** The active workspace holds a window. */
function hasWindows() {
  if (!workspacesEnabled()) return document.querySelector('#tile-grid .tile') != null;
  const ws = getWorkspacesList()[activeWorkspaceIndex()];
  return !!ws && ws.windows.length > 0;
}

/** Free windows float over the desktop, so the widgets stay under them. */
function floatingWindows() {
  return getLayout()?.mode === 'windows' && !hasFullscreenWindow();
}

function covered() {
  if (isPhone()) return document.documentElement.dataset.phoneHome !== '1';
  if (editing) return false;
  // Tiles (and a fullscreen window) fill the screen and cover them.
  if (floatingWindows()) return false;
  return hasWindows();
}

function isVisible() {
  return !document.hidden && !covered();
}

/* ── Widget catalogue ───────────────────────────────────────── */

async function loadDefs(force = false) {
  const next = new Map();
  let child = null;
  for (const w of CORE_WIDGETS) {
    // The night sky is a child's: elsewhere it is not offered.
    if (w.child) {
      if (child === null) child = await import('../familyTrophies.js').then((m) => m.isChild()).catch(() => false);
      if (!child) continue;
    }
    next.set(keyOf('core', w.id), {
      plugin: 'core',
      id: w.id,
      def: w,
      name: t(`widgets.core.${w.id}.name`, null, w.name),
      description: t(`widgets.core.${w.id}.description`, null, w.description || ''),
      icon: w.icon || 'ui/grid',
      category: t('widgets.system', null, 'System'),
      digest: '',
    });
  }
  let plugins = [];
  try {
    plugins = await refreshPluginCatalog({ force });
  } catch (_) { /* offline: keep the core ones */ }
  for (const p of plugins || []) {
    // Every installed plugin: `enabled` only says the window is open in this
    // session, and a widget must keep working with the window closed.
    if (!Array.isArray(p.widgets)) continue;
    try {
      await loadPluginCatalog(new URL(`../../plugins/${p.name}/widget.js`, import.meta.url));
    } catch (_) { /* untranslated names fall back to widgets.json */ }
    for (const w of p.widgets) {
      if (!w || typeof w.id !== 'string') continue;
      next.set(keyOf(p.name, w.id), {
        plugin: p.name,
        id: w.id,
        def: w,
        name: t(`plugin.${p.name}.widget.${w.id}.name`, null, w.name || w.id),
        description: t(`plugin.${p.name}.widget.${w.id}.description`, null, w.description || ''),
        icon: w.icon || 'ui/puzzle',
        category: p.category || '',
        digest: p.digest || '',
      });
    }
  }
  defs = next;
}

function moduleFor(plugin) {
  if (plugin === 'core') return Promise.resolve({ default: Object.fromEntries(CORE_WIDGETS.map((w) => [w.id, w])) });
  const digest = [...defs.values()].find((d) => d.plugin === plugin)?.digest || '';
  const cached = modules.get(plugin);
  if (cached && cached.digest === digest) return cached.promise;
  const url = new URL(`../../plugins/${plugin}/widget.js`, import.meta.url);
  if (digest) url.searchParams.set('v', digest.slice(0, 12));
  const promise = import(url.href);
  modules.set(plugin, { digest, promise });
  return promise;
}

/* ── Mounting ───────────────────────────────────────────────── */

function ctxFor(item, entry) {
  return {
    plugin: item.plugin,
    widget: item.widget,
    get size() { return { w: entry.size.w, h: entry.size.h }; },
    get config() { return { ...(currentItem(item.id)?.config || {}) }; },
    setConfig(patch) {
      let next = null;
      const items = itemsIn(store, currentSlot()).map((it) => {
        if (it.id !== item.id) return it;
        next = { ...it.config, ...patch };
        return { ...it, config: next };
      });
      save(withItems(store, currentSlot(), items));
      // Tell the widget, so a setting chosen from the cog redraws it.
      if (next) {
        try { entry.ctrl?.config?.({ ...next }); } catch (err) { console.warn('widget config failed', err); }
      }
    },
    open(args = {}) {
      if (item.plugin === 'core') return;
      void openPluginWith(item.plugin, args);
    },
    visible: () => isVisible(),
    onVisible(cb) {
      entry.listeners.add(cb);
      return () => entry.listeners.delete(cb);
    },
  };
}

function currentItem(id) {
  return itemsIn(store, currentSlot()).find((it) => it.id === id) || null;
}

function unmountEntry(id) {
  const entry = mounted.get(id);
  if (!entry) return;
  entry.ro?.disconnect();
  try { entry.ctrl?.unmount?.(); } catch (err) { console.warn('widget unmount failed', err); }
  entry.el.remove();
  mounted.delete(id);
}

function unavailable(body, text) {
  body.textContent = '';
  const box = document.createElement('div');
  box.className = 'ui-widget-empty';
  box.append(icon('ui/puzzle', { size: 22 }));
  const span = document.createElement('span');
  span.textContent = text;
  box.append(span);
  body.append(box);
}

async function mountEntry(item, entry) {
  const meta = defs.get(keyOf(item.plugin, item.widget));
  entry.key = keyOf(item.plugin, item.widget) + (meta?.digest || '');
  entry.missing = !meta;
  if (!meta) {
    entry.el.classList.add('is-missing');
    unavailable(entry.body, t('widgets.unavailable', null, 'Widget not available'));
    return;
  }
  entry.el.classList.remove('is-missing');
  try {
    const mod = await moduleFor(item.plugin);
    if (mounted.get(item.id) !== entry) return;
    const impl = (mod.default || mod)?.[item.widget];
    if (!impl?.mount) throw new Error(`no widget '${item.widget}'`);
    entry.impl = impl;
    entry.body.textContent = '';
    entry.ctrl = impl.mount(entry.body, ctxFor(item, entry)) || null;
    // The edit tools were drawn before the module arrived: add its cog now.
    if (editing) decorate(entry, { ...(currentItem(item.id) || item), ...entry.size });
  } catch (err) {
    console.warn(`widget ${item.plugin}/${item.widget} failed`, err);
    unavailable(entry.body, t('widgets.unavailable', null, 'Widget not available'));
  }
}

/**
 * The same cells can change size in pixels (the phone's columns follow the
 * screen width, known only once laid out): the widget hears `resize` again
 * so it can recount what fits.
 */
function watchBox(entry) {
  if (typeof ResizeObserver === 'undefined') return;
  let last = '';
  let frame = 0;
  entry.ro = new ResizeObserver(([rec]) => {
    const box = `${Math.round(rec.contentRect.width)}x${Math.round(rec.contentRect.height)}`;
    if (box === last) return;
    const first = !last;
    last = box;
    if (first) return;
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(() => {
      try { entry.ctrl?.resize?.({ ...entry.size }); } catch (err) { console.warn('widget resize failed', err); }
    });
  });
  entry.ro.observe(entry.el);
}

function place(el, it) {
  el.style.gridColumn = `${it.x + 1} / span ${it.w}`;
  el.style.gridRow = `${it.y + 1} / span ${it.h}`;
}

function render() {
  renderQueued = false;
  if (!store) return;
  const grid = currentGrid();
  const other = grid === deskGrid ? phoneGrid : deskGrid;
  // Widgets live in one place at a time: leaving the phone layout (or the
  // desktop) unmounts the other side's.
  for (const [id, entry] of mounted) {
    if (entry.el.parentNode !== grid) unmountEntry(id);
  }
  if (other) other.textContent = '';
  if (!grid) return;
  const g = geometry();
  grid.style.setProperty('--wd-cell', `${g.cell}px`);
  grid.style.setProperty('--wd-gap', `${g.gap}px`);
  grid.style.setProperty('--wd-cols', String(g.cols));
  const items = itemsIn(store, currentSlot());
  const shown = arrange(items, g.cols, g.rows);
  const keep = new Set(shown.map((it) => it.id));
  for (const id of [...mounted.keys()]) if (!keep.has(id)) unmountEntry(id);
  const rowsUsed = shown.reduce((n, it) => Math.max(n, it.y + it.h), 0);
  if (isPhone()) {
    grid.style.gridTemplateRows = `repeat(${Math.max(rowsUsed + (editing ? 2 : 0), editing ? 2 : 0)}, ${g.cell}px)`;
    phoneBlock?.classList.toggle('is-empty', !shown.length && !editing);
  } else {
    grid.style.gridTemplateRows = `repeat(${g.rows}, ${g.cell}px)`;
  }
  for (const it of shown) {
    let entry = mounted.get(it.id);
    const meta = defs.get(keyOf(it.plugin, it.widget));
    const key = keyOf(it.plugin, it.widget) + (meta?.digest || '');
    // Remount when the plugin's files changed, or when a widget drawn as
    // missing (the catalogue had not arrived yet) can now be drawn.
    if (entry && (entry.key !== key || (entry.missing && meta))) {
      unmountEntry(it.id);
      entry = null;
    }
    if (!entry) {
      const el = document.createElement('div');
      el.className = 'desk-widget';
      el.dataset.id = it.id;
      el.dataset.widget = keyOf(it.plugin, it.widget);
      const body = document.createElement('div');
      body.className = 'desk-widget-body ui-widget';
      el.append(body);
      entry = { el, body, ctrl: null, impl: null, key, size: { w: it.w, h: it.h }, listeners: new Set() };
      watchBox(entry);
      mounted.set(it.id, entry);
      grid.append(el);
      void mountEntry(it, entry);
    }
    if (entry.el.parentNode !== grid) grid.append(entry.el);
    place(entry.el, it);
    entry.el.dataset.size = `${it.w}x${it.h}`;
    if (entry.size.w !== it.w || entry.size.h !== it.h) {
      entry.size = { w: it.w, h: it.h };
      try { entry.ctrl?.resize?.({ ...entry.size }); } catch (err) { console.warn('widget resize failed', err); }
    }
    decorate(entry, it);
  }
  syncVisibility();
}

function queueRender() {
  if (renderQueued) return;
  renderQueued = true;
  requestAnimationFrame(render);
}

/**
 * Tells the widgets whether they show. `refresh` also tells visible widgets
 * again when nothing changed: a widget takes "visible" as "reload now", so a
 * shell that comes back to the front (focus, page shown again) reads what
 * changed elsewhere (the API, another device) instead of waiting for its
 * next periodic reload.
 */
// Focus comes back each time a click leaves a window's iframe: reload at
// most this often.
const REFRESH_GAP_MS = 5000;
let lastRefresh = 0;

function syncVisibility(refresh = false) {
  const hide = covered();
  layer?.classList.toggle('is-covered', hide && !isPhone());
  // Under windows the widgets drop their blur: it is redrawn every frame a
  // window moves over them, which makes dragging a window stutter.
  layer?.classList.toggle('is-under-windows', !hide && !isPhone() && !editing && floatingWindows() && hasWindows());
  const visible = isVisible();
  const now = Date.now();
  const again = refresh === true && visible && now - lastRefresh > REFRESH_GAP_MS;
  if (visible === lastVisible && !again) return;
  lastVisible = visible;
  if (visible) lastRefresh = now;
  for (const entry of mounted.values()) {
    for (const cb of entry.listeners) {
      try { cb(visible); } catch (_) { /* one widget must not stop the rest */ }
    }
  }
}

/* ── Saving ─────────────────────────────────────────────────── */

function save(next) {
  store = next;
  setWidgetStore(store);
  queueRender();
}

function setItems(items) {
  save(withItems(store, currentSlot(), items));
}

export function setWidgetMode(mode) {
  save(withMode(store, mode, workspaceCount()));
  renderBar();
}

/* ── Edit mode ──────────────────────────────────────────────── */

function decorate(entry, it) {
  let tools = entry.el.querySelector(':scope > .desk-widget-edit');
  if (!editing) {
    tools?.remove();
    return;
  }
  if (!tools) {
    tools = document.createElement('div');
    tools.className = 'desk-widget-edit';
    const actions = document.createElement('div');
    actions.className = 'desk-widget-tools';
    const size = document.createElement('span');
    size.className = 'desk-widget-size';
    const handle = document.createElement('span');
    handle.className = 'desk-widget-resize';
    handle.setAttribute('aria-hidden', 'true');
    tools.append(actions, size, handle);
    entry.el.append(tools);
    tools.addEventListener('pointerdown', (e) => onEditPointer(e, entry.el.dataset.id));
  }
  const actions = tools.querySelector('.desk-widget-tools');
  actions.textContent = '';
  const meta = defs.get(keyOf(it.plugin, it.widget));
  if (entry.impl?.settings) {
    actions.append(toolBtn('ui/settings', t('widgets.settings', null, 'Settings'), (e) => openSettings(it.id, e)));
  }
  actions.append(toolBtn('ui/trash', t('widgets.remove', null, 'Remove'), () => removeWidget(it.id)));
  const max = meta ? maxSize(meta.def) : { w: it.w, h: it.h };
  tools.querySelector('.desk-widget-size').textContent = meta && (max.w !== it.w || max.h !== it.h)
    ? `${sizeText(it)} · max ${sizeText(max)}` : sizeText(it);
  tools.querySelector('.desk-widget-resize').hidden = !meta || allowedSizes(meta.def).length < 2;
}

function toolBtn(name, label, onClick) {
  const b = document.createElement('button');
  b.type = 'button';
  b.className = 'desk-widget-tool';
  b.title = label;
  b.setAttribute('aria-label', label);
  b.append(icon(name, { size: 16 }));
  b.addEventListener('pointerdown', (e) => e.stopPropagation());
  b.addEventListener('click', (e) => {
    e.stopPropagation();
    onClick(e);
  });
  return b;
}

function openSettings(id, e) {
  const entry = mounted.get(id);
  const it = currentItem(id);
  if (!entry?.impl?.settings || !it) return;
  let list = [];
  try { list = entry.impl.settings(ctxFor(it, entry)) || []; } catch (err) { console.warn(err); }
  if (!list.length) return;
  const r = e.currentTarget?.getBoundingClientRect?.() || { left: e.clientX, bottom: e.clientY };
  openContextMenu(list.map((x) => (x.type ? x : { type: 'item', ...x })), r.left, r.bottom + 4);
}

function removeWidget(id) {
  unmountEntry(id);
  setItems(itemsIn(store, currentSlot()).filter((it) => it.id !== id));
}

/** Where a pointer is, in cells of the grid on screen. */
function cellAt(x, y) {
  const grid = currentGrid();
  const g = geometry();
  const r = grid.getBoundingClientRect();
  const step = g.cell + g.gap;
  return { cx: (x - r.left) / step, cy: (y - r.top) / step, g };
}

function showDrop(cand, ok) {
  const grid = currentGrid();
  let drop = grid.querySelector(':scope > .desk-widget-drop');
  if (!cand) {
    drop?.remove();
    return;
  }
  if (!drop) {
    drop = document.createElement('div');
    drop.className = 'desk-widget-drop';
    grid.append(drop);
  }
  drop.classList.toggle('is-bad', !ok);
  place(drop, cand);
}

function onEditPointer(e, id) {
  if (e.button !== 0) return;
  const it = currentItem(id);
  const entry = mounted.get(id);
  if (!it || !entry) return;
  const meta = defs.get(keyOf(it.plugin, it.widget));
  const resizing = e.target.closest('.desk-widget-resize') != null;
  e.preventDefault();
  e.stopPropagation();
  const start = cellAt(e.clientX, e.clientY);
  const g = start.g;
  const items = arrange(itemsIn(store, currentSlot()), g.cols, g.rows);
  const self = items.find((x) => x.id === id) || it;
  const grabX = start.cx - self.x;
  const grabY = start.cy - self.y;
  let cand = null;
  entry.el.classList.add(resizing ? 'is-resizing' : 'is-moving');
  const move = (ev) => {
    const c = cellAt(ev.clientX, ev.clientY);
    if (resizing) {
      const w = Math.max(1, Math.round(c.cx - self.x));
      const h = Math.max(1, Math.round(c.cy - self.y));
      const s = meta ? nearestSize(meta.def, w, h) : { w: self.w, h: self.h };
      cand = { ...self, w: Math.min(s.w, g.cols), h: s.h };
    } else {
      cand = { ...self, x: Math.round(c.cx - grabX), y: Math.round(c.cy - grabY) };
      entry.el.style.translate = `${(c.cx - start.cx) * (g.cell + g.gap)}px ${(c.cy - start.cy) * (g.cell + g.gap)}px`;
    }
    showDrop(cand, fits(items, cand, g.cols, g.rows, id));
  };
  const up = () => {
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up);
    window.removeEventListener('pointercancel', up);
    entry.el.classList.remove('is-moving', 'is-resizing');
    entry.el.style.translate = '';
    showDrop(null);
    if (cand && fits(items, cand, g.cols, g.rows, id)) {
      setItems(items.map((x) => (x.id === id ? { ...x, x: cand.x, y: cand.y, w: cand.w, h: cand.h } : x)));
    } else queueRender();
  };
  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', up);
  window.addEventListener('pointercancel', up);
}

export function addWidget(plugin, widget, at = null) {
  const meta = defs.get(keyOf(plugin, widget));
  if (!meta) return false;
  const g = geometry();
  const size = defaultSize(meta.def);
  const items = arrange(itemsIn(store, currentSlot()), g.cols, g.rows);
  const w = Math.min(size.w, g.cols);
  let spot = null;
  if (at) {
    const cand = { x: at.x, y: at.y, w, h: size.h };
    if (fits(items, cand, g.cols, g.rows)) spot = at;
  }
  spot = spot || firstFree(items, w, size.h, g.cols, g.rows);
  if (!spot) {
    flash(t('widgets.full', null, 'No room left for this widget'));
    return false;
  }
  setItems([...items, { id: uid(), plugin, widget, x: spot.x, y: spot.y, w, h: size.h, config: {} }]);
  return true;
}

function flash(text) {
  window.dispatchEvent(new CustomEvent('app:toast', { detail: { message: text } }));
}

export function isEditingWidgets() {
  return editing;
}

/** Enter or leave edit mode; `{ panel: true }` also opens the list of widgets to add. */
export function editWidgets(on = true, { panel: openList = false } = {}) {
  if (on === editing) {
    if (on && openList) void loadDefs().then(() => renderPanel(true));
    return;
  }
  editing = on;
  document.body.classList.toggle('widgets-editing', on);
  if (on) {
    renderBar();
    void loadDefs().then(() => { renderPanel(openList); queueRender(); });
  } else {
    bar?.remove();
    bar = null;
    closePanel();
  }
  queueRender();
}

function renderBar() {
  if (!editing) return;
  if (!bar) {
    bar = document.createElement('div');
    bar.className = 'desk-widgets-bar';
    bar.setAttribute('role', 'toolbar');
    document.body.append(bar);
  }
  bar.textContent = '';
  const add = barBtn('ui/plus', t('widgets.add', null, 'Add widgets'), () => togglePanel(), { text: !isPhone() });
  add.classList.toggle('is-on', !!panel);
  bar.append(add);
  if (!isPhone() && workspacesEnabled()) {
    const perWs = store.mode === 'workspace';
    bar.append(barBtn(perWs ? 'ui/layers' : 'ui/grid', perWs
      ? t('widgets.modeWorkspace', null, 'Different on each workspace')
      : t('widgets.modeShared', null, 'Same on every workspace'), (e) => {
      const r = e.currentTarget.getBoundingClientRect();
      openContextMenu([
        { type: 'heading', label: t('widgets.layout', null, 'Widgets') },
        { type: 'item', label: t('widgets.modeShared', null, 'Same on every workspace'), checked: !perWs, onClick: () => setWidgetMode('shared') },
        { type: 'item', label: t('widgets.modeWorkspace', null, 'Different on each workspace'), checked: perWs, onClick: () => setWidgetMode('workspace') },
      ], r.left, r.top - 8);
    }, { text: true }));
  }
  bar.append(barBtn('ui/check', t('widgets.done', null, 'Done'), () => editWidgets(false), { text: !isPhone(), primary: true }));
}

function barBtn(name, label, onClick, { text = false, primary = false } = {}) {
  const b = document.createElement('button');
  b.type = 'button';
  b.className = `desk-widgets-bar-btn${primary ? ' is-primary' : ''}${text ? '' : ' is-icon'}`;
  b.title = label;
  b.setAttribute('aria-label', label);
  b.append(icon(name, { size: 16 }));
  if (text) {
    const s = document.createElement('span');
    s.textContent = label;
    b.append(s);
  }
  b.addEventListener('click', onClick);
  return b;
}

/* ── The widget panel ───────────────────────────────────────── */

function togglePanel() {
  if (panel) closePanel();
  else renderPanel(true);
  renderBar();
}

function closePanel() {
  panel?.remove();
  panel = null;
}

function renderPanel(open = false) {
  if (!editing || (!panel && !open)) return;
  if (!panel) {
    panel = document.createElement('aside');
    panel.className = 'desk-widgets-panel';
    panel.setAttribute('aria-label', t('widgets.title', null, 'Widgets'));
    document.body.append(panel);
  }
  const focusSearch = panel.contains(document.activeElement) && document.activeElement.tagName === 'INPUT';
  panel.textContent = '';
  const head = document.createElement('div');
  head.className = 'desk-widgets-panel-head';
  const title = document.createElement('h2');
  title.append(icon('ui/grid', { size: 18 }), document.createTextNode(t('widgets.title', null, 'Widgets')));
  head.append(title, toolBtn('ui/close', t('widgets.close', null, 'Close'), () => { closePanel(); renderBar(); }));
  const search = document.createElement('label');
  search.className = 'desk-widgets-search';
  const input = document.createElement('input');
  input.type = 'search';
  input.placeholder = t('widgets.search', null, 'Search widgets');
  input.value = panelQuery;
  input.addEventListener('input', () => { panelQuery = input.value; renderList(); });
  search.append(icon('ui/search', { size: 16 }), input);
  const chips = document.createElement('div');
  chips.className = 'desk-widgets-chips';
  const cats = [...new Set([...defs.values()].map((d) => d.category).filter(Boolean))].sort();
  for (const c of ['', ...cats]) {
    const chip = document.createElement('button');
    chip.type = 'button';
    chip.className = `desk-widgets-chip${c === panelCategory ? ' is-on' : ''}`;
    chip.textContent = c || t('widgets.all', null, 'All');
    chip.addEventListener('click', () => { panelCategory = c; renderPanel(); });
    chips.append(chip);
  }
  const list = document.createElement('div');
  list.className = 'desk-widgets-list';
  const hint = document.createElement('p');
  hint.className = 'desk-widgets-hint';
  hint.textContent = isPhone()
    ? t('widgets.tapHint', null, 'Tap a widget to add it to the home screen.')
    : t('widgets.dragHint', null, 'Drag a widget onto the desktop, or click it to add it.');
  panel.append(head, search, chips, list, hint);
  renderList();
  if (focusSearch) input.focus();

  function renderList() {
    list.textContent = '';
    const q = panelQuery.trim().toLowerCase();
    const rows = [...defs.values()]
      .filter((d) => !panelCategory || d.category === panelCategory)
      .filter((d) => !q || `${d.name} ${d.description} ${d.plugin}`.toLowerCase().includes(q))
      .sort((a, b) => a.name.localeCompare(b.name));
    if (!rows.length) {
      const none = document.createElement('p');
      none.className = 'desk-widgets-hint';
      none.textContent = t('widgets.none', null, 'No widgets to add');
      list.append(none);
    }
    for (const d of rows) list.append(panelItem(d));
  }
}

function pluginLabel(name) {
  if (name === 'core') return t('widgets.desktop', null, 'Desktop');
  return t(`plugin.${name}.name`, null, name.charAt(0).toUpperCase() + name.slice(1));
}

function panelItem(d) {
  const row = document.createElement('button');
  row.type = 'button';
  row.className = 'desk-widgets-item';
  const prev = document.createElement('span');
  prev.className = 'desk-widgets-item-icon';
  prev.append(icon(d.icon, { size: 22 }));
  const text = document.createElement('span');
  text.className = 'desk-widgets-item-text';
  const name = document.createElement('span');
  name.className = 'desk-widgets-item-name';
  name.textContent = d.name;
  const sub = document.createElement('span');
  sub.className = 'desk-widgets-item-sub';
  sub.textContent = d.description || pluginLabel(d.plugin);
  const sizes = document.createElement('span');
  sizes.className = 'desk-widgets-item-sizes';
  for (const s of allowedSizes(d.def)) {
    const b = document.createElement('b');
    b.textContent = sizeText(s);
    sizes.append(b);
  }
  text.append(name, sub, sizes);
  row.append(prev, text);
  row.addEventListener('pointerdown', (e) => startPanelDrag(e, d, row));
  row.addEventListener('click', () => {
    if (row.dataset.dragged === '1') { row.dataset.dragged = ''; return; }
    if (addWidget(d.plugin, d.id) && isPhone()) { closePanel(); renderBar(); }
  });
  return row;
}

function startPanelDrag(e, d, row) {
  if (e.button !== 0 || isPhone()) return;
  const sx = e.clientX;
  const sy = e.clientY;
  let ghost = null;
  let cand = null;
  const size = defaultSize(d.def);
  const g = geometry();
  const items = arrange(itemsIn(store, currentSlot()), g.cols, g.rows);
  const move = (ev) => {
    if (!ghost && Math.hypot(ev.clientX - sx, ev.clientY - sy) < 6) return;
    if (!ghost) {
      ghost = document.createElement('div');
      ghost.className = 'desk-widget-ghost';
      ghost.style.width = `${size.w * g.cell + (size.w - 1) * g.gap}px`;
      ghost.style.height = `${size.h * g.cell + (size.h - 1) * g.gap}px`;
      ghost.append(icon(d.icon, { size: 28 }));
      const label = document.createElement('span');
      label.textContent = d.name;
      ghost.append(label);
      document.body.append(ghost);
      row.dataset.dragged = '1';
    }
    ghost.style.left = `${ev.clientX - 30}px`;
    ghost.style.top = `${ev.clientY - 30}px`;
    const c = cellAt(ev.clientX - 30, ev.clientY - 30);
    const onGrid = !panel?.contains(document.elementFromPoint(ev.clientX, ev.clientY));
    cand = onGrid ? { x: Math.round(c.cx), y: Math.round(c.cy), w: Math.min(size.w, g.cols), h: size.h } : null;
    showDrop(cand, !!cand && fits(items, cand, g.cols, g.rows));
  };
  const up = () => {
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up);
    window.removeEventListener('pointercancel', up);
    showDrop(null);
    if (!ghost) return;
    ghost.remove();
    if (cand) addWidget(d.plugin, d.id, { x: cand.x, y: cand.y });
  };
  window.addEventListener('pointermove', move);
  window.addEventListener('pointerup', up);
  window.addEventListener('pointercancel', up);
}

/* ── The menu entries other modules show ────────────────────── */

/** Desktop / phone home right-click: edit the widgets, and the widget's own. */
export function widgetMenuEntries(target) {
  const el = target?.closest?.('.desk-widget');
  const id = el?.dataset?.id;
  const out = [];
  if (id) {
    const it = currentItem(id);
    const entry = mounted.get(id);
    const meta = it && defs.get(keyOf(it.plugin, it.widget));
    if (meta) out.push({ type: 'heading', label: meta.name });
    if (entry?.impl?.settings && it) {
      let list = [];
      try { list = entry.impl.settings(ctxFor(it, entry)) || []; } catch (_) { /* none */ }
      for (const x of list) out.push(x.type ? x : { type: 'item', ...x });
      if (list.length) out.push({ type: 'separator' });
    }
    out.push({ type: 'item', label: t('widgets.remove', null, 'Remove'), icon: 'ui/trash', onClick: () => removeWidget(id) });
  }
  out.push({ type: 'item', label: t('widgets.edit', null, 'Edit widgets'), icon: 'ui/grid', onClick: () => editWidgets(true) });
  return out;
}

/** The phone home's widget block; launcher.js puts it above the apps. */
export function phoneWidgetsElement() {
  ensurePhoneBlock();
  queueRender();
  return phoneBlock;
}

function ensurePhoneBlock() {
  if (phoneBlock) return;
  phoneBlock = document.createElement('section');
  phoneBlock.className = 'desk-widgets desk-widgets--phone';
  phoneGrid = document.createElement('div');
  phoneGrid.className = 'desk-widgets-grid';
  phoneBlock.append(phoneGrid);
}

/* ── Start ──────────────────────────────────────────────────── */

export function initWidgets() {
  if (started) return;
  started = true;
  store = getWidgetStore();
  const app = document.getElementById('app');
  layer = document.createElement('section');
  layer.id = 'desk-widgets';
  layer.className = 'desk-widgets desk-widgets--desktop';
  deskGrid = document.createElement('div');
  deskGrid.className = 'desk-widgets-grid';
  layer.append(deskGrid);
  const tiles = document.getElementById('tile-grid');
  if (app && tiles) app.insertBefore(layer, tiles);
  else app?.append(layer);
  ensurePhoneBlock();

  void loadDefs().then(queueRender);
  const reread = () => { store = getWidgetStore(); queueRender(); renderBar(); };
  window.addEventListener('preferences:loaded', reread);
  // Whoever wrote the layout (this module included), draw what is stored.
  window.addEventListener('widgets:store', reread);
  window.addEventListener('plugins:changed', () => void loadDefs(true).then(() => { renderPanel(); queueRender(); }));
  window.addEventListener('desktop:changed', queueRender);
  window.addEventListener('resize', queueRender);
  document.addEventListener('visibilitychange', () => syncVisibility(true));
  window.addEventListener('focus', () => syncVisibility(true));
  window.addEventListener('pageshow', (e) => { if (e.persisted) syncVisibility(true); });
  new MutationObserver(queueRender).observe(document.documentElement, {
    attributes: true, attributeFilter: ['data-phone', 'data-phone-home'],
  });
  document.addEventListener('keydown', (e) => {
    if (!editing || e.key !== 'Escape') return;
    e.preventDefault();
    e.stopPropagation();
    // Escape first clears the panel's search, then leaves edit mode.
    const field = document.activeElement;
    if (field?.tagName === 'INPUT' && panel?.contains(field) && field.value) {
      field.value = '';
      field.dispatchEvent(new Event('input'));
      return;
    }
    editWidgets(false);
  }, true);
}
