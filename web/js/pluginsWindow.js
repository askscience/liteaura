/**
 * pluginsWindow.js — the Plugins window, a software centre.
 *
 * The window bar holds three views as tabs, Explore · Installed · Updates
 * (with a count), a search button and a menu (install from a file, install
 * activity, refresh). Pages open over a view with Back in the bar (and the
 * phone's Back, `pushBack`): an app's page, a category, the activity log.
 *
 *  - Explore: a hero of featured apps from the LiteAura plugin catalogue
 *    (`/api/plugins/catalog`, `src/plugins/catalog.rs`) with their real
 *    screenshots, the categories as tiles, cards picked from the catalogue
 *    and the Craft suite (`/api/plugins/store`, `craftStore.js`).
 *  - Installed: how many, how many on and their size; the updates waiting;
 *    every installed app as a row of a boxed list with its switch and menu.
 *  - Updates: the system and Ollama (`systemUpdates.js`, the Updates plugin is
 *    its engine) and the apps, with "Update all" and automatic updates.
 *  - An app's page: a large icon and name, the one action it offers now, its
 *    screenshots, a row of facts, the description and what changed in this
 *    version, in the user's language (the catalogue's store page, served by
 *    the server: `scripts/plugin-catalog.py store`), then its settings.
 *
 * Installing and uninstalling is server-wide; turning a plugin on or off is
 * per user.
 */
import { apiFetch, getToken } from './api.js';
import { refreshActivePlugins, refreshPluginCatalog } from './activePlugins.js';
import {
  element as el, listReveal, toast, button, iconButton, emptyState, searchBar, select, toggle,
  confirmDialog, segmented, heroBanner, pushBack, pullRefresh, icon, eyebrow,
} from '../ui/index.js';
import { pluginIconEl } from './pluginIcon.js';
import { pickFiles } from './files.js';
import { openContextMenu } from './contextMenu.js';
import {
  getPluginLayout, setPluginLayout, getStoreAutoUpdate, setStoreAutoUpdate, isPluginPinned, setPluginPinned,
} from './preferences.js';
import {
  loadStore, refreshStore, installCraftApp, setCraftMcp, craftAppBusy, storeSnapshot,
  storeWaitingForNetwork, storeLoadFailed,
} from './craftStore.js';
import { t, tp } from './i18n.js';
import {
  loadSystemUpdates, onSystemUpdatesChange, systemPendingCount, renderOverview, renderSystemBlocks,
  systemHistory, systemSignature,
} from './systemUpdates.js';

export const PLUGINS_WINDOW = 'plugins';

const TABS = ['explore', 'installed', 'updates'];
/** Section names other code opens (`selectSection`) and the tab each is in. */
const SECTION_ALIASES = { apps: 'explore', craft: 'explore', discover: 'explore', activity: 'installed' };

let tileEl = null;
let refs = null;
let cleanups = [];
let plugins = [];
let activeSet = new Set();
let pluginsLoaded = false;
let query = '';
let searching = false;
let busy = false;
let tab = 'explore';
/** Pages open over the tab, newest last: `{ page: 'app', kind, id }`,
 *  `{ page: 'category', cat }`, `{ page: 'activity' }`, `{ page: 'craft' }`. */
let pages = [];
let releaseBack = null;
/** The LiteAura plugin catalogue (`/api/plugins/catalog`), null until loaded. */
let catalog = null;
let catalogFailed = false;
let storePollTimer = null;
let storeBusySeen = new Set();
let catalogBusySeen = new Set();
let revealNext = true;
let lastSignature = '';
/** Store icons by Craft app id, screenshots by SHA-256: promises of object
 *  URLs (or null), and the ones already resolved. */
const iconUrls = new Map();
const shotUrls = new Map();
const shotReady = new Map();

function on(target, event, handler, opts) {
  target?.addEventListener(event, handler, opts);
  cleanups.push(() => target?.removeEventListener(event, handler, opts));
}

function niceName(p) {
  return p.name.charAt(0).toUpperCase() + p.name.slice(1);
}

/** A catalogue summary reads "Music: plays your library"; under the name the
 *  "Music:" is said already. */
function lineOf(text) {
  const m = /^([^:]{1,32}):\s+(\S.*)$/s.exec(String(text || '').trim());
  if (!m || m[1].trim().split(/\s+/).length > 3) return String(text || '');
  return m[2].charAt(0).toUpperCase() + m[2].slice(1);
}

function categoryOf(p) {
  return (p.category || '').trim() || 'Other';
}

/** A category as published (`Office`, `Media`…), in the user's language. */
function categoryLabel(cat) {
  if (!cat || cat === 'Other') return t('plugins.categoryOther', null, 'Other');
  return t(`plugins.cat.${cat}`, null, cat);
}

function notifyPluginsChanged(opened) {
  localStorage.setItem('plugins.changed', String(Date.now()));
  window.dispatchEvent(new CustomEvent('plugins:changed', { detail: opened ? { opened } : undefined }));
}

function formatSize(bytes) {
  if (!bytes) return '';
  const mb = bytes / (1024 * 1024);
  return `${mb.toFixed(mb < 10 ? 1 : 0)} MB`;
}

function storeApps() {
  return storeSnapshot()?.apps || [];
}

function craftApp(id) {
  return storeApps().find((app) => app.id === id) || null;
}

function needsUpdate(app) {
  return !!app.installed_version && (app.update_available || app.mcp_pending);
}

function pendingUpdates() {
  return storeApps().filter((a) => needsUpdate(a) || (a.installed_version && craftAppBusy(a)));
}

function authHeaders() {
  const headers = {};
  const token = getToken();
  if (token) headers.Authorization = `Bearer ${token}`;
  return headers;
}

/* ── Data ───────────────────────────────────────────────────── */

async function loadCatalog({ refresh = false } = {}) {
  try {
    const res = await apiFetch(refresh ? '/api/plugins/catalog/refresh' : '/api/plugins/catalog',
      refresh ? { method: 'POST' } : undefined);
    catalog = res?.data || null;
    catalogFailed = false;
  } catch (_) {
    catalogFailed = true;
  }
  if (refs) render();
}

function catalogApps() {
  return catalog?.plugins || [];
}

function catalogApp(name) {
  return catalogApps().find((a) => a.name === name) || null;
}

function catalogBusy(app) {
  return app?.state === 'downloading' || app?.state === 'installing';
}

function catalogUpdates() {
  return catalogApps().filter((a) => a.update_available || (a.installed_version && catalogBusy(a)));
}

function updateCount() {
  return pendingUpdates().length + catalogUpdates().length + systemPendingCount();
}

/** Replace a plugin changed on this machine with the store's version. */
async function restoreFromCatalog(app) {
  const ok = await confirmDialog(t('plugins.storeVersionConfirm', { name: app.name, version: app.version },
    `Install ${app.name} ${app.version} from the store? The changes made on this computer will be lost.`));
  if (ok) await installFromCatalog(app.name);
}

async function installFromCatalog(name) {
  try {
    await apiFetch('/api/plugins/catalog/install', { method: 'POST', body: JSON.stringify({ name }) });
    toast(t('plugins.storeInstallingToast', { name: niceName({ name }) }, `Installing ${niceName({ name })}…`));
  } catch (e) {
    toast(e.message || t('plugins.installFailed', null, 'Install failed'), { type: 'error' });
  }
  await loadCatalog();
}

async function loadPlugins(force = false) {
  try {
    const [list, active] = await Promise.all([
      refreshPluginCatalog({ force }),
      refreshActivePlugins({ force }),
    ]);
    plugins = list || [];
    activeSet = new Set(active || []);
    pluginsLoaded = true;
  } catch (e) {
    plugins = [];
    activeSet = new Set();
    pluginsLoaded = false;
    toast(e.message || t('plugins.loadFailed', null, "Couldn't load plugins"), { type: 'error' });
  }
  if (refs) render();
}

async function loadStoreAndRender() {
  try { await loadStore(); } catch (_) { /* the page shows the state */ }
  if (refs) render();
}

async function onPluginAction(action, name) {
  if (!refs || busy) return;
  busy = true;
  refs.root.classList.add('is-busy');
  const endpoint = action === 'uninstall' ? '/api/plugins/uninstall'
    : action === 'activate' ? '/api/plugins/activate'
      : '/api/plugins/deactivate';
  try {
    await apiFetch(endpoint, { method: 'POST', body: JSON.stringify({ name }) });
    toast(action === 'uninstall' ? t('plugins.removed', { name }, `Removed ${name}`)
      : action === 'activate' ? t('plugins.activated', { name }, `Activated ${name}`)
        : t('plugins.deactivated', { name }, `Deactivated ${name}`));
    notifyPluginsChanged(action === 'activate' ? name : undefined);
  } catch (err) {
    toast(err.message || t('plugins.actionFailed', null, 'Action failed'), { type: 'error' });
  } finally {
    busy = false;
    refs?.root.classList.remove('is-busy');
  }
}

/* ── One app, whatever it is ────────────────────────────────── */

/**
 * The facts about a catalogue app (`app`), a Craft app (`craft`) or another
 * installed plugin (`plugin`), so every page reads them the same way.
 */
function describe(kind, id) {
  if (kind === 'app') {
    const app = catalogApp(id);
    if (!app) return null;
    return {
      kind, id, app,
      name: niceName(app),
      line: lineOf(app.summary || app.description),
      text: app.description || app.summary || '',
      by: 'LiteAura',
      version: app.installed_version || app.version,
      size: formatSize(app.size),
      installed: !!app.installed_version,
      system: !!app.system,
      active: activeSet.has(app.name),
      cat: categoryOf(app),
      category: categoryLabel(categoryOf(app)),
      changes: app.changes || [],
      screenshots: app.screenshots || [],
    };
  }
  if (kind === 'craft') {
    const app = craftApp(id);
    if (!app) return null;
    return {
      kind, id, app,
      name: app.name,
      line: app.tagline || '',
      text: app.description || app.tagline || '',
      by: app.publisher || 'ArtCraft',
      color: app.color || null,
      version: app.installed_version || app.latest_version || '',
      size: formatSize(app.asset_size),
      installed: !!app.installed_version,
      active: activeSet.has(app.id),
      community: !!app.community,
      fresh: !!app.discovered && !app.installed_version,
      cat: 'Craft',
      category: 'Craft',
      changes: [],
      screenshots: [],
    };
  }
  const p = plugins.find((x) => x.name === id);
  if (!p) return null;
  return {
    kind, id, p,
    name: niceName(p),
    line: lineOf(p.summary || p.description),
    text: p.description || p.summary || '',
    by: p.author || 'LiteAura',
    version: p.version,
    size: '',
    installed: true,
    active: activeSet.has(p.name),
    cat: categoryOf(p),
    category: categoryLabel(categoryOf(p)),
    changes: [],
    screenshots: [],
  };
}

/** What a busy, failed or outdated app says about itself; '' otherwise. */
function stateText(d) {
  const app = d.app;
  if (!app) return '';
  const working = d.kind === 'app' ? catalogBusy(app) : d.kind === 'craft' && craftAppBusy(app);
  if (working) {
    return app.state === 'downloading'
      ? t('plugins.storeDownloading', { percent: app.progress ?? 0 }, `Downloading ${app.progress ?? 0}%`)
      : t('plugins.storeInstallingNow', null, 'Installing…');
  }
  if (app.state === 'failed') return t('plugins.installFailed', null, 'Install failed');
  if (d.kind === 'craft' && app.waiting_for_network) return t('plugins.storeWaitingForConnection', null, 'Waiting for connection');
  return '';
}

function isWorking(d) {
  return d.kind === 'app' ? catalogBusy(d.app) : d.kind === 'craft' && craftAppBusy(d.app);
}

function progressOf(d) {
  return d.app?.state === 'downloading' ? (d.app.progress ?? 0) : 100;
}

function hasUpdate(d) {
  return d.kind === 'app' ? !!d.app.update_available : d.kind === 'craft' && needsUpdate(d.app);
}

function latestOf(d) {
  return d.kind === 'app' ? d.app.version : d.app?.latest_version || '';
}

function hasWindow(d) {
  if (d.id === 'keyboard') return false;
  if (d.kind === 'craft') return d.installed;
  const p = plugins.find((x) => x.name === d.id);
  return d.installed && !!p && !!(p.surface || p.web_app);
}

/* ── Pictures ───────────────────────────────────────────────── */

function storeIconUrl(id) {
  if (!iconUrls.has(id)) {
    iconUrls.set(id, fetch(`/api/plugins/store/icon?id=${encodeURIComponent(id)}`, { headers: authHeaders() })
      .then((res) => (res.ok ? res.blob() : null))
      .then((blob) => (blob ? URL.createObjectURL(blob) : null))
      .catch(() => null));
  }
  return iconUrls.get(id);
}

/** A screenshot's object URL; the first ask starts the download and a render
 *  follows when it lands. */
function shotUrl(sha) {
  if (!shotUrls.has(sha)) {
    shotUrls.set(sha, fetch(`/api/plugins/catalog/screenshot/${encodeURIComponent(sha)}`, { headers: authHeaders() })
      .then((res) => (res.ok ? res.blob() : null))
      .then((blob) => (blob ? URL.createObjectURL(blob) : null))
      .catch(() => null)
      .then((url) => {
        shotReady.set(sha, url);
        return url;
      }));
  }
  return shotUrls.get(sha);
}

/** An app's icon on a rounded tile: the Craft app's own picture, or the
 *  plugin's icon from the icon set. */
function appIcon(d, size = 48) {
  const tile = el('span', `pw-av${d.installed ? ' is-on' : ''}${d.kind === 'craft' ? ' is-craft' : ''}`);
  tile.style.setProperty('--av', `${size}px`);
  if (d.color) tile.style.setProperty('--app-color', d.color);
  if (d.kind !== 'craft') {
    tile.appendChild(pluginIconEl(d.id, { size: Math.round(size * 0.5), fallback: 'ui/puzzle' }));
    return tile;
  }
  tile.appendChild(el('span', 'pw-av-letter', d.name.charAt(0)));
  void storeIconUrl(d.id).then((url) => {
    if (!url) return;
    const img = document.createElement('img');
    img.alt = '';
    img.decoding = 'async';
    img.src = url;
    img.addEventListener('load', () => tile.classList.add('has-image'), { once: true });
    tile.appendChild(img);
  });
  return tile;
}

/* ── Actions ────────────────────────────────────────────────── */

async function openCraftApp(app) {
  if (!activeSet.has(app.id)) await onPluginAction('activate', app.id);
  window.dispatchEvent(new CustomEvent('plugin:focus', { detail: { name: app.id } }));
}

function openPlugin(name) {
  window.dispatchEvent(new CustomEvent('plugin:focus', { detail: { name } }));
}

async function installFromStore(id, name) {
  try {
    await installCraftApp(id);
    toast(t('plugins.storeInstallingToast', { name }, `Installing ${name}…`));
    await loadStoreAndRender();
  } catch (e) {
    toast(e.message || t('plugins.installFailed', null, 'Install failed'), { type: 'error' });
  }
}

async function installAllFromStore({ updatesOnly = false, confirm = true } = {}) {
  const catalogRefreshing = storeSnapshot()?.refreshing === true;
  const apps = storeApps()
    .filter((app) => !craftAppBusy(app) && !app.waiting_for_network
      && (!catalogRefreshing || app.latest_version)
      && (updatesOnly ? needsUpdate(app) : (!app.installed_version || needsUpdate(app))));
  if (!apps.length) {
    toast(storeWaitingForNetwork()
      ? t('plugins.storeWaitingForConnection', null, 'Waiting for connection')
      : t('plugins.storeAllCurrent', null, 'Every Craft app is up to date'));
    return;
  }
  const cliBytes = (app) => (app.mcp_available && (!app.mcp_installed || app.mcp_pending) ? (app.mcp_size || 0) : 0);
  const bytes = apps.reduce((sum, app) => sum + (app.asset_size || 0) + cliBytes(app), 0);
  const size = bytes ? ` (~${formatSize(bytes)})` : '';
  if (confirm && !await confirmDialog(t('plugins.storeInstallAllConfirm', { count: apps.length, size },
    `Install ${apps.length} apps${size}?`))) return;
  for (const app of apps) {
    try {
      await installCraftApp(app.id);
    } catch (e) {
      toast(e.message || t('plugins.installFailed', null, 'Install failed'), { type: 'error' });
    }
  }
  toast(t('plugins.storeQueued', { count: apps.length }, `Installing ${apps.length} apps`));
  await loadStoreAndRender();
}

/** Update every app with a newer version, from the catalogue and the Craft
 *  store, without asking again. */
async function updateAllApps() {
  for (const app of catalogUpdates().filter((a) => !catalogBusy(a))) {
    try {
      await apiFetch('/api/plugins/catalog/install', { method: 'POST', body: JSON.stringify({ name: app.name }) });
    } catch (e) {
      toast(e.message || t('plugins.installFailed', null, 'Install failed'), { type: 'error' });
    }
  }
  if (pendingUpdates().some((a) => !craftAppBusy(a))) await installAllFromStore({ updatesOnly: true, confirm: false });
  await loadCatalog();
  render();
}

async function setCraftAiControl(app, enable) {
  if (enable && app.installed_version) {
    const size = app.mcp_size ? ` (~${formatSize(app.mcp_size)})` : '';
    const confirmed = await confirmDialog(t('plugins.storeAiControlConfirm', { name: app.name, size },
      `Give the AI control of ${app.name}${size}? It can drive the app while its window is open; focus mode narrows it to the apps you focus.`));
    if (!confirmed) { lastSignature = ''; render(); return; }
  }
  try {
    await setCraftMcp(app.id, enable);
    toast(enable
      ? (app.installed_version
        ? t('plugins.storeAiControlOn', { name: app.name }, `${app.name}: AI control is ready`)
        : t('plugins.storeAiControlWithApp', { name: app.name }, `${app.name}: AI control installs with the app`))
      : t('plugins.storeAiControlOff', { name: app.name }, `${app.name}: AI control removed`));
  } catch (e) {
    toast(e.message || t('plugins.installFailed', null, 'Install failed'), { type: 'error' });
  }
  await loadStoreAndRender();
}

/**
 * The one thing an app offers now, as `{ label, icon, run, primary }`, or
 * null (busy, or nothing to do).
 */
function primaryAction(d) {
  if (isWorking(d)) return null;
  const app = d.app;
  if (d.kind === 'app') {
    if (!d.installed) return { label: t('plugins.install', null, 'Install'), icon: 'ui/plus', primary: true, run: () => void installFromCatalog(app.name) };
    if (app.update_available) return { label: t('plugins.storeUpdate', null, 'Update'), icon: 'ui/download', primary: true, run: () => void installFromCatalog(app.name) };
    // Changed on this machine: the store's newer version replaces it only
    // when the user asks, and they are told the changes go.
    if (app.store_newer) return { label: t('plugins.storeVersion', { version: app.version }, `Store ${app.version}`), icon: 'ui/history', run: () => void restoreFromCatalog(app) };
  }
  if (d.kind === 'craft') {
    const waiting = app.waiting_for_network || (storeSnapshot()?.refreshing && !app.latest_version);
    if (!d.installed) {
      return { label: t('plugins.install', null, 'Install'), icon: 'ui/plus', primary: true, disabled: waiting || !app.latest_version, run: () => void installFromStore(app.id, app.name) };
    }
    if (needsUpdate(app)) return { label: t('plugins.storeUpdate', null, 'Update'), icon: 'ui/download', primary: true, run: () => void installFromStore(app.id, app.name) };
    return { label: t('plugins.open', null, 'Open'), icon: 'ui/expand', run: () => void openCraftApp(app) };
  }
  if (!d.active) return { label: t('ctx.activate', null, 'Turn on'), icon: 'ui/power', primary: true, run: () => void onPluginAction('activate', d.id) };
  if (hasWindow(d)) return { label: t('plugins.open', null, 'Open'), icon: 'ui/expand', run: () => openPlugin(d.id) };
  return null;
}

/** The action as a pill (an app's page, the hero) or a round button (cards). */
function actionPill(d, { size } = {}) {
  const a = primaryAction(d);
  if (!a) return null;
  return button({
    label: a.label, icon: a.icon, variant: a.primary ? 'primary' : 'ghost', size, disabled: a.disabled,
    className: 'pw-pill',
    onClick: (e) => { e.stopPropagation(); a.run(); },
  });
}

function actionRound(d) {
  if (isWorking(d)) {
    const ring = el('span', 'pw-ring');
    ring.style.setProperty('--p', String(progressOf(d)));
    ring.title = stateText(d);
    return ring;
  }
  const a = primaryAction(d);
  if (!a) {
    const done = el('span', 'pw-done');
    done.appendChild(icon('ui/check', { size: 16 }));
    done.title = t('plugins.storeInstalled', null, 'Installed');
    return done;
  }
  return iconButton({
    icon: a.icon, label: a.label, variant: a.primary ? 'primary' : 'ghost', disabled: a.disabled,
    className: 'pw-round',
    onClick: (e) => { e.stopPropagation(); a.run(); },
  });
}

/** The ⋮ menu of an installed app. */
function appMenu(d, anchor) {
  const entries = [];
  if (hasWindow(d) && d.active) {
    entries.push({ type: 'item', label: t('plugins.open', null, 'Open'), icon: 'ui/expand', onClick: () => (d.kind === 'craft' ? void openCraftApp(d.app) : openPlugin(d.id)) });
  }
  entries.push({ type: 'item', label: t('plugins.about', null, 'About'), icon: 'ui/info', onClick: () => openPage({ page: 'app', kind: d.kind, id: d.id }) });
  entries.push({
    type: 'item',
    label: t('plugins.inBar', null, 'In the bar'),
    icon: 'ui/pin',
    checked: isPluginPinned(d.id),
    onClick: () => { setPluginPinned(d.id, !isPluginPinned(d.id)); },
  });
  if (removable(d)) {
    entries.push({ type: 'separator' });
    entries.push({ type: 'item', label: t('plugins.removeShort', null, 'Remove'), icon: 'ui/trash', danger: true, onClick: () => void askRemove(d) });
  }
  const r = anchor.getBoundingClientRect();
  openContextMenu(entries, r.left, r.bottom + 4);
}

function removable(d) {
  return d.installed && !isWorking(d) && !(d.kind === 'app' && d.system);
}

async function askRemove(d) {
  const ok = await confirmDialog(t('plugins.uninstallConfirm', { name: d.name }, `Remove plugin “${d.name}”? Its saved data will be kept.`));
  if (!ok) return;
  if (pages.some((p) => p.page === 'app' && p.id === d.id)) closePages();
  await onPluginAction('uninstall', d.id);
}

/* ── Building blocks ────────────────────────────────────────── */

function heading(text, more) {
  const h = el('h2', 'pw-h2', text);
  if (more) {
    const link = el('button', 'pw-more', more.label);
    link.type = 'button';
    link.addEventListener('click', more.onClick);
    h.appendChild(link);
  }
  return h;
}

function sectionLine(text, action) {
  const s = el('div', 'pw-sec');
  s.appendChild(eyebrow(text));
  if (action) s.appendChild(action);
  return s;
}

function emptyBox(o) {
  const box = el('div', 'pw-empty');
  box.appendChild(emptyState(o));
  return box;
}

/** A card of the Explore grids: icon, name, one line, a round action. */
function card(d) {
  const c = el('div', 'pw-card');
  c.dataset.key = `${d.kind}:${d.id}`;
  c.tabIndex = 0;
  c.setAttribute('role', 'button');
  c.setAttribute('aria-label', d.name);
  const text = el('div', 'pw-grow');
  const name = el('div', 'pw-nm', d.name);
  if (d.fresh) name.appendChild(el('span', 'pw-tag', t('plugins.storeNew', null, 'New')));
  text.append(name, el('div', 'pw-sm', stateText(d) || d.line));
  c.append(appIcon(d), text, actionRound(d));
  const open = () => openPage({ page: 'app', kind: d.kind, id: d.id });
  c.addEventListener('click', open);
  c.addEventListener('keydown', (e) => {
    if (e.target === c && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); open(); }
  });
  return c;
}

function cards(list) {
  const grid = el('div', 'pw-cards');
  list.filter(Boolean).forEach((d) => grid.appendChild(card(d)));
  return grid;
}

/** A row of a boxed list: icon, name and version, a line, then controls. */
function itemRow(d, { controls = [], meta = '' } = {}) {
  const r = el('div', 'pw-item');
  r.dataset.key = `${d.kind}:${d.id}`;
  r.tabIndex = 0;
  r.setAttribute('role', 'button');
  r.setAttribute('aria-label', d.name);
  if (isWorking(d)) {
    r.classList.add('is-busy');
    r.style.setProperty('--p', String(progressOf(d)));
  }
  const text = el('div', 'pw-grow');
  const name = el('div', 'pw-nm', d.name);
  if (d.version) name.appendChild(el('small', 'pw-ver', `v${d.version}`));
  text.append(name, el('div', 'pw-sm', stateText(d) || d.line));
  r.append(appIcon(d, 44), text);
  if (meta) r.appendChild(el('span', 'pw-meta', meta));
  for (const c of controls) if (c) r.appendChild(c);
  const open = () => openPage({ page: 'app', kind: d.kind, id: d.id });
  r.addEventListener('click', (e) => { if (!e.target.closest('button, .ui-toggle, a')) open(); });
  r.addEventListener('keydown', (e) => {
    if (e.target === r && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); open(); }
  });
  return r;
}

function box(rows, className = '') {
  const b = el('div', `pw-box ${className}`.trim());
  rows.filter(Boolean).forEach((r) => b.appendChild(r));
  return b;
}

function moreButton(d) {
  const more = iconButton({ icon: 'ui/more', label: t('common.more', null, 'More'), variant: 'quiet', size: 'sm' });
  more.addEventListener('click', (e) => { e.stopPropagation(); appMenu(d, more); });
  return more;
}

function onSwitch(d) {
  const sw = toggle({ checked: d.active, onChange: (v) => void onPluginAction(v ? 'activate' : 'deactivate', d.id) });
  sw.setAttribute('aria-label', t('plugins.turnedOn', null, 'Turned on'));
  sw.disabled = isWorking(d) || busy;
  return sw;
}

/** An update row: the versions and one download button. */
function updateRow(d) {
  const ver = el('span', 'pw-upver');
  ver.append(el('span', '', `${d.app.installed_version || ''} → `), el('b', '', latestOf(d) || ''));
  const go = isWorking(d) ? null : iconButton({
    icon: 'ui/download', label: t('plugins.storeUpdate', null, 'Update'), variant: 'primary', className: 'pw-round',
    onClick: (e) => {
      e.stopPropagation();
      if (d.kind === 'app') void installFromCatalog(d.id);
      else void installFromStore(d.id, d.name);
    },
  });
  const r = itemRow(d, { meta: d.size, controls: [ver, go] });
  r.querySelector('.pw-ver')?.remove();
  const sm = r.querySelector('.pw-sm');
  if (sm && !stateText(d) && d.changes.length) sm.textContent = d.changes.join(' · ');
  return r;
}

function storeMissing() {
  const waiting = storeWaitingForNetwork();
  const failed = storeLoadFailed();
  return emptyBox({
    icon: waiting ? 'ui/network' : (failed ? 'ui/warning' : 'ui/download'),
    title: waiting
      ? t('plugins.storeWaitingForConnection', null, 'Waiting for connection')
      : failed ? t('plugins.storeUnavailable', null, 'Store unavailable') : t('plugins.storeConnecting', null, 'Connecting…'),
    body: !failed || waiting
      ? t('plugins.storeConnectingBody', null, 'The app catalog will load on its own as soon as the network is ready.')
      : t('plugins.storeUnavailableBody', null, 'The catalog could not be loaded. Check the connection and try again.'),
  });
}

function catalogMissing() {
  if (!catalog) {
    return emptyBox({
      icon: catalogFailed ? 'ui/warning' : 'ui/download',
      title: catalogFailed ? t('plugins.storeUnavailable', null, 'Store unavailable') : t('plugins.storeConnecting', null, 'Connecting…'),
      body: t('plugins.storeConnectingBody', null, 'The app catalog will load on its own as soon as the network is ready.'),
    });
  }
  // No network is a wait; any other error is a catalogue that is not there.
  const waiting = catalog.error && catalog.offline;
  return emptyBox({
    icon: waiting ? 'ui/network' : catalog.error ? 'ui/warning' : 'ui/check',
    title: waiting ? t('plugins.storeWaitingForConnection', null, 'Waiting for connection')
      : catalog.error ? t('plugins.appsUnavailable', null, 'Catalogue unavailable')
        : t('plugins.appsNone', null, 'Nothing to install'),
    body: waiting ? t('plugins.storeConnectingBody', null, 'The app catalog will load on its own as soon as the network is ready.')
      : catalog.error ? t('plugins.appsUnavailableBody', null, 'No app catalogue is published for this version yet. Installed apps keep working.')
        : '',
  });
}

/* ── Explore ────────────────────────────────────────────────── */

/** Featured apps: the ones with screenshots, not installed first, turning
 *  with the day so the hero is not always the same. */
function featured() {
  const withShots = catalogApps().filter((a) => a.screenshots?.length);
  const pool = withShots.length ? withShots : catalogApps();
  const day = Math.floor(Date.now() / 86400000);
  const ordered = [...pool].sort((a, b) => (!!a.installed_version - !!b.installed_version) || a.name.localeCompare(b.name));
  const fresh = ordered.filter((a) => !a.installed_version);
  const list = fresh.length >= 3 ? fresh : ordered;
  const start = list.length ? day % list.length : 0;
  return [...list.slice(start), ...list.slice(0, start)].slice(0, 4);
}

function hero() {
  const items = featured().map((app) => {
    const d = describe('app', app.name);
    const sha = app.screenshots?.[0]?.sha256;
    if (sha && !shotReady.has(sha)) void shotUrl(sha).then(() => { if (refs) render(); });
    const a = primaryAction(d);
    return {
      image: sha ? shotReady.get(sha) || undefined : undefined,
      kicker: `${t('plugins.featured', null, 'Featured')} · ${d.category}`,
      title: d.name,
      meta: d.line,
      actions: [
        a ? { label: a.label, icon: a.icon, primary: true, onClick: a.run } : null,
        { label: t('plugins.about', null, 'About'), icon: 'ui/info', onClick: () => openPage({ page: 'app', kind: 'app', id: app.name }) },
      ].filter(Boolean),
    };
  });
  if (!items.length) return null;
  const banner = heroBanner({ items, className: 'pw-hero' });
  banner.addEventListener('click', (e) => {
    if (e.target.closest('button')) return;
    const title = banner.querySelector('.ui-hero-title')?.textContent;
    const app = featured().find((a) => niceName(a) === title);
    if (app) openPage({ page: 'app', kind: 'app', id: app.name });
  });
  return banner;
}

function categoryTiles() {
  const counts = new Map();
  for (const a of catalogApps()) counts.set(categoryOf(a), (counts.get(categoryOf(a)) || 0) + 1);
  const grid = el('div', 'pw-cats');
  const order = [...counts.keys()].sort((a, b) => counts.get(b) - counts.get(a) || a.localeCompare(b));
  for (const cat of order) {
    const tile = el('button', 'pw-cat');
    tile.type = 'button';
    tile.append(el('b', '', categoryLabel(cat)),
      el('span', 'pw-cat-n', tp('plugins.countApps', counts.get(cat), null, `${counts.get(cat)} apps`)));
    tile.addEventListener('click', () => openPage({ page: 'category', cat }));
    grid.appendChild(tile);
  }
  if (storeApps().length) {
    const tile = el('button', 'pw-cat');
    tile.type = 'button';
    tile.append(el('b', '', t('plugins.tabStore', null, 'Craft apps')),
      el('span', 'pw-cat-n', tp('plugins.countApps', storeApps().length, null, `${storeApps().length} apps`)));
    tile.addEventListener('click', () => openPage({ page: 'craft' }));
    grid.appendChild(tile);
  }
  return grid;
}

function renderExplore(body) {
  const apps = catalogApps();
  if (apps.length) {
    const h = hero();
    if (h) body.appendChild(h);
    body.appendChild(heading(t('plugins.categoriesTitle', null, 'Categories')));
    body.appendChild(categoryTiles());
    // Not installed first, then by name; the rest is a category away.
    const picks = [...apps].sort((a, b) => (!!a.installed_version - !!b.installed_version) || a.name.localeCompare(b.name))
      .slice(0, 9).map((a) => describe('app', a.name));
    body.appendChild(heading(t('plugins.pickedForYou', null, 'Picked for you'),
      apps.length > 9 ? { label: t('plugins.seeAll', null, 'See all'), onClick: () => openPage({ page: 'category', cat: '*' }) } : null));
    body.appendChild(cards(picks));
  } else {
    body.appendChild(catalogMissing());
  }
  const craft = storeApps();
  if (craft.length) {
    body.appendChild(heading(t('plugins.tabStore', null, 'Craft apps'),
      { label: t('plugins.seeAll', null, 'See all'), onClick: () => openPage({ page: 'craft' }) }));
    const ordered = [...craft.filter((a) => a.discovered), ...craft.filter((a) => !a.discovered)];
    body.appendChild(cards(ordered.slice(0, 6).map((a) => describe('craft', a.id))));
  } else if (!storeSnapshot() && apps.length) {
    body.appendChild(heading(t('plugins.tabStore', null, 'Craft apps')));
    body.appendChild(storeMissing());
  }
}

function renderCategory(body, cat) {
  const all = cat === '*';
  body.appendChild(el('h1', 'pw-big', all ? t('plugins.tabApps', null, 'Apps') : categoryLabel(cat)));
  const apps = catalogApps().filter((a) => all || categoryOf(a) === cat)
    .sort((a, b) => a.name.localeCompare(b.name));
  body.appendChild(apps.length ? cards(apps.map((a) => describe('app', a.name))) : catalogMissing());
}

function renderCraft(body) {
  const data = storeSnapshot();
  const head = el('div', 'pw-big');
  head.append(el('span', '', t('plugins.tabStore', null, 'Craft apps')));
  body.appendChild(head);
  body.appendChild(el('p', 'pw-lede', t('plugins.subtitleCraft', null, 'The Craft suite, each app in a window of its own. Installed in one step, kept up to date, and open to the assistant if you want it.')));
  if (!data) { body.appendChild(storeMissing()); return; }
  const apps = data.apps || [];
  const missing = apps.filter((a) => !a.installed_version && !craftAppBusy(a) && a.latest_version);
  if (missing.length > 1) {
    body.appendChild(sectionLine(tp('plugins.countApps', apps.length, null, `${apps.length} apps`), button({
      label: t('plugins.getAll', null, 'Get all'), icon: 'ui/download', variant: 'ghost', size: 'sm',
      onClick: () => void installAllFromStore(),
    })));
  }
  const ordered = [...apps.filter((a) => a.discovered), ...apps.filter((a) => !a.discovered)];
  body.appendChild(cards(ordered.map((a) => describe('craft', a.id))));
}

/* ── Installed ──────────────────────────────────────────────── */

function installedList() {
  const craftIds = new Set(storeApps().map((a) => a.id));
  return plugins.map((p) => {
    if (craftIds.has(p.name)) return describe('craft', p.name);
    if (catalogApp(p.name)) return describe('app', p.name);
    return describe('plugin', p.name);
  }).filter(Boolean).sort((a, b) => a.name.localeCompare(b.name));
}

function appUpdates() {
  return [
    ...catalogUpdates().map((a) => describe('app', a.name)),
    ...pendingUpdates().map((a) => describe('craft', a.id)),
  ].filter(Boolean);
}

function renderInstalled(body) {
  if (!pluginsLoaded) return;
  const list = installedList();
  const bytes = list.reduce((sum, d) => sum + (d.app?.size || d.app?.asset_size || 0), 0);
  const big = el('div', 'pw-big');
  big.append(el('span', '', tp('plugins.countPlugins', list.length, null, `${list.length} plugins`)),
    eyebrow([t('plugins.countActive', { count: list.filter((d) => d.active).length }, `Active: ${list.filter((d) => d.active).length}`), formatSize(bytes)].filter(Boolean).join(' · ')));
  body.appendChild(big);

  // A bar of what the space goes to, by category.
  if (bytes) {
    const byCat = new Map();
    for (const d of list) byCat.set(d.category, (byCat.get(d.category) || 0) + (d.app?.size || d.app?.asset_size || 0));
    const top = [...byCat.entries()].filter(([, b]) => b).sort((a, b) => b[1] - a[1]).slice(0, 3);
    const storage = el('div', 'pw-storage');
    const bar = el('div', 'pw-bar');
    top.forEach(([, b], i) => {
      const seg = el('i', `pw-bar-${i}`);
      seg.style.width = `${Math.max(2, (b / bytes) * 100).toFixed(1)}%`;
      bar.appendChild(seg);
    });
    storage.append(bar, eyebrow(top.map(([c]) => c).join(' · ')));
    body.appendChild(storage);
  }

  const ups = appUpdates();
  if (ups.length) {
    const all = ups.some((d) => !isWorking(d))
      ? button({ label: t('plugins.updateAll', null, 'Update all'), variant: 'ghost', size: 'sm', onClick: () => void updateAllApps() })
      : null;
    body.appendChild(sectionLine(t('plugins.updatesReady', null, 'Updates ready'), all));
    // The first few; the Updates tab has them all.
    const rows = ups.slice(0, 3).map(updateRow);
    if (ups.length > 3) {
      const rest = el('button', 'pw-item pw-item--more', t('plugins.seeAllCount', { count: ups.length }, `See all ${ups.length}`));
      rest.type = 'button';
      rest.addEventListener('click', () => setTab('updates'));
      rows.push(rest);
    }
    body.appendChild(box(rows, 'pw-box--dark'));
  }

  if (!list.length) {
    body.appendChild(emptyBox({
      icon: 'ui/puzzle',
      title: t('plugins.none', null, 'No plugins installed'),
      body: t('plugins.noneBody', null, 'LiteAura is running in its bare form. Install a plugin to add apps and new skills for the assistant.'),
    }));
    return;
  }
  body.appendChild(sectionLine(t('plugins.onThisComputer', null, 'On this computer'), el('span', 'pw-sec-end', t('plugins.turnedOn', null, 'Turned on'))));
  body.appendChild(box(list.map((d) => itemRow(d, { meta: d.size, controls: [moreButton(d), onSwitch(d)] }))));
}

/* ── Updates ────────────────────────────────────────────────── */

function renderUpdates(body) {
  const ups = appUpdates();
  const appCount = ups.length;
  const total = appCount + systemPendingCount();
  const big = el('div', 'pw-big');
  big.append(el('span', '', t('plugins.tabUpdates', null, 'Updates')),
    eyebrow(total ? t('plugins.metaUpdates', { count: total }, `${total} to update`) : t('plugins.allUpToDate', null, 'Everything is up to date')));
  body.appendChild(big);

  const busyApps = ups.filter(isWorking);
  const appsPercent = busyApps.length
    ? busyApps.reduce((sum, d) => sum + progressOf(d), 0) / busyApps.length
    : null;
  body.appendChild(renderOverview({
    count: appCount,
    busy: busyApps.length > 0,
    percent: appsPercent,
    updateAll: () => void updateAllApps(),
  }));
  for (const block of renderSystemBlocks()) body.appendChild(block);

  const check = iconButton({ icon: 'ui/refresh', label: t('plugins.storeCheck', null, 'Check for updates'), variant: 'quiet', size: 'sm' });
  check.addEventListener('click', async () => {
    check.setLoading?.(true);
    void loadCatalog({ refresh: true });
    void loadSystemUpdates(true);
    try { await refreshStore(); } catch (e) {
      toast(storeWaitingForNetwork()
        ? t('plugins.storeWaitingForConnection', null, 'Waiting for connection')
        : (e.message || t('plugins.storeUnavailable', null, 'Store unavailable')), { type: 'error' });
    } finally {
      check.setLoading?.(false);
      render();
    }
  });
  const actions = el('span', 'pw-sec-actions');
  if (ups.some((d) => !isWorking(d))) {
    actions.appendChild(button({ label: t('plugins.updateAll', null, 'Update all'), variant: 'ghost', size: 'sm', onClick: () => void updateAllApps() }));
  }
  actions.appendChild(check);
  body.appendChild(sectionLine(t('plugins.tabApps', null, 'Apps'), actions));
  if (ups.length) {
    body.appendChild(box(ups.map(updateRow), 'pw-box--dark'));
  } else if (!storeSnapshot() && !catalog) {
    body.appendChild(storeMissing());
  } else {
    body.appendChild(el('p', 'pw-note', getStoreAutoUpdate()
      ? t('plugins.allUpToDateAuto', null, 'New versions install on their own.')
      : t('plugins.allUpToDateManual', null, 'New versions will show here.')));
  }
  const auto = toggle({ checked: getStoreAutoUpdate(), onChange: (v) => { setStoreAutoUpdate(v); lastSignature = ''; render(); } });
  auto.setAttribute('aria-label', t('plugins.storeAuto', null, 'Update automatically'));
  body.appendChild(box([settingRow(t('plugins.storeAuto', null, 'Update automatically'), auto)]));
}

/* ── An app's page ──────────────────────────────────────────── */

function settingRow(label, control, hint = '') {
  const r = el('div', 'pw-setting');
  const text = el('div', 'pw-grow');
  text.appendChild(el('div', 'pw-setting-label', label));
  if (hint) text.appendChild(el('div', 'pw-sm', hint));
  r.append(text, control);
  return r;
}

function windowMode(id, label) {
  const mode = select({
    options: [
      { value: 'tile', label: t('plugins.layoutTile', null, 'Tile') },
      { value: 'full', label: t('ctx.fullscreen', null, 'Full screen') },
    ],
    value: getPluginLayout(id),
    onChange: (value) => {
      setPluginLayout(id, value);
      toast(value === 'full'
        ? t('plugins.opensAsFull', { name: label }, `${label}: opens full screen`)
        : t('plugins.opensAsTile', { name: label }, `${label}: opens as a tile`), { type: 'info' });
    },
  });
  mode.querySelector('select')?.setAttribute('aria-label', t('plugins.windowMode', null, 'Opens as'));
  return settingRow(t('plugins.windowMode', null, 'Opens as'), mode);
}

/** The screenshots: a row that scrolls, with a button to the next ones. */
function screenshots(d) {
  if (!d.screenshots.length) return null;
  const wrap = el('div', 'pw-shots');
  const strip = el('div', 'pw-shots-strip');
  strip.tabIndex = 0;
  strip.setAttribute('aria-label', t('plugins.screenshots', null, 'Screenshots'));
  for (const s of d.screenshots) {
    const shot = el('div', 'pw-shot');
    if (s.width && s.height) shot.style.aspectRatio = `${s.width} / ${s.height}`;
    const ready = shotReady.get(s.sha256);
    const put = (url) => {
      if (!url) { shot.classList.add('is-missing'); return; }
      const img = document.createElement('img');
      img.alt = '';
      img.decoding = 'async';
      img.src = url;
      shot.appendChild(img);
    };
    if (shotReady.has(s.sha256)) put(ready);
    else void shotUrl(s.sha256).then(put);
    strip.appendChild(shot);
  }
  const step = (dir) => strip.scrollBy({ left: dir * strip.clientWidth * 0.8, behavior: 'smooth' });
  const prev = iconButton({ icon: 'ui/chevron-left', label: t('common.previous', null, 'Previous'), className: 'pw-shots-nav is-prev', onClick: () => step(-1) });
  const next = iconButton({ icon: 'ui/chevron-right', label: t('common.next', null, 'Next'), className: 'pw-shots-nav is-next', onClick: () => step(1) });
  const sync = () => {
    prev.hidden = strip.scrollLeft < 8;
    next.hidden = strip.scrollLeft + strip.clientWidth >= strip.scrollWidth - 8;
  };
  strip.addEventListener('scroll', sync, { passive: true });
  requestAnimationFrame(sync);
  wrap.append(strip, prev, next);
  return wrap;
}

function badges(d) {
  const items = [];
  const add = (ic, value, label, strong = false) => {
    if (!value) return;
    const b = el('div', 'pw-badge');
    const circle = el('span', `pw-badge-ico${strong ? ' is-strong' : ''}`);
    circle.appendChild(icon(ic, { size: 16 }));
    b.append(circle, el('b', '', value), el('span', 'pw-badge-label', label));
    items.push(b);
  };
  if (d.kind === 'app') {
    add('ui/shield', t('plugins.badgeSigned', null, 'Signed'), t('plugins.badgeSignedBody', null, 'Verified catalogue'), true);
  } else if (d.kind === 'craft') {
    add('ui/shield', d.community ? t('plugins.community', null, 'Community') : d.by, t('plugins.infoPublisher', null, 'Publisher'), !d.community);
  } else {
    add('ui/shield', d.by, t('plugins.infoPublisher', null, 'Publisher'), true);
  }
  add('ui/download', d.size, t('plugins.badgeDownload', null, 'Download'));
  add('ui/info', d.version && `v${d.version}`, hasUpdate(d) ? `→ v${latestOf(d)}` : t('plugins.infoVersion', null, 'Version'));
  add('ui/grid', d.category, t('plugins.infoCategory', null, 'Category'));
  if (d.kind === 'craft' && d.app.mcp_available) {
    add('ui/brain', d.app.mcp_enabled !== false ? t('plugins.statusOnShort', null, 'On') : t('plugins.statusOff', null, 'Off'), t('plugins.storeAiControl', null, 'AI control'));
  } else {
    add('ui/power', d.installed ? (d.active ? t('plugins.activeBadge', null, 'Active') : t('plugins.statusOff', null, 'Off')) : t('plugins.statusNotInstalled', null, 'Not installed'), t('plugins.infoStatus', null, 'Status'));
  }
  const row = el('div', 'pw-badges');
  row.style.setProperty('--n', String(items.length));
  items.forEach((b) => row.appendChild(b));
  return row;
}

function renderApp(body, ref) {
  const d = describe(ref.kind, ref.id);
  if (!d) {
    body.appendChild(emptyBox({ icon: 'ui/puzzle', title: t('plugins.noMatch', null, 'No matching plugins') }));
    return;
  }
  const head = el('div', 'pw-head');
  head.dataset.contentTitle = '';
  const title = el('div', 'pw-grow');
  title.append(el('h1', 'pw-title', d.name),
    el('div', 'pw-by', [d.by, d.category, d.version && `v${d.version}`].filter(Boolean).join(' · ')));
  const act = el('div', 'pw-act');
  if (d.installed) act.appendChild(moreButton(d));
  const pill = actionPill(d);
  if (pill) act.appendChild(pill);
  if (isWorking(d) || d.app?.state === 'failed') {
    const bar = el('div', `pw-progress${d.app.state === 'failed' ? ' is-failed' : ''}`);
    bar.style.setProperty('--p', String(d.app.state === 'failed' ? 100 : progressOf(d)));
    bar.appendChild(el('span', 'pw-progress-text', d.app.state === 'failed' ? (d.app.error || stateText(d)) : stateText(d)));
    act.appendChild(bar);
  }
  head.append(appIcon(d, 96), title, act);
  body.appendChild(head);

  const shots = screenshots(d);
  if (shots) body.appendChild(shots);
  body.appendChild(badges(d));

  const two = el('div', `pw-two${d.changes.length ? '' : ' is-single'}`);
  const about = el('div', 'pw-about');
  for (const para of String(d.text || '').split(/\n{2,}/).filter(Boolean)) about.appendChild(el('p', '', para));
  two.appendChild(about);
  if (d.changes.length) {
    const news = el('div', 'pw-new');
    news.appendChild(el('h4', '', t('plugins.whatsNew', { version: latestOf(d) || d.version }, `What's new in ${latestOf(d) || d.version}`)));
    const ul = el('ul');
    d.changes.forEach((line) => ul.appendChild(el('li', '', line)));
    news.appendChild(ul);
    two.appendChild(news);
  }
  body.appendChild(two);

  // Settings: AI control, on/off, the bar, how its window opens.
  const rows = [];
  if (d.kind === 'craft' && d.app.mcp_available) {
    const app = d.app;
    const ai = toggle({ checked: app.mcp_enabled !== false, onChange: (v) => void setCraftAiControl(app, v) });
    ai.setAttribute('aria-label', t('plugins.storeAiControlName', { name: app.name }, `AI control for ${app.name}`));
    ai.disabled = craftAppBusy(app);
    rows.push(settingRow(t('plugins.storeAiControl', null, 'AI control'), ai,
      app.mcp_installed && app.mcp_version
        ? t('plugins.storeAiControlVersion', { version: app.mcp_version }, `AI control v${app.mcp_version}`)
        : t('plugins.storeAiControlIncluded', null, 'Installs with the app')));
  }
  if (d.installed && d.kind !== 'craft') rows.push(settingRow(t('plugins.turnedOn', null, 'Turned on'), onSwitch(d)));
  if (d.installed) {
    // Kept in the bar like a dock; an open window shows in the bar anyway.
    const bar = toggle({ checked: isPluginPinned(d.id), onChange: (v) => setPluginPinned(d.id, v) });
    bar.setAttribute('aria-label', t('plugins.inBar', null, 'In the bar'));
    rows.push(settingRow(t('plugins.inBar', null, 'In the bar'), bar));
  }
  if (hasWindow(d) && d.active) rows.push(windowMode(d.id, d.name));
  if (d.kind === 'plugin' && d.p.api_level) {
    rows.push(settingRow(t('plugins.infoApi', null, 'API'), el('span', 'pw-meta', String(d.p.api_level))));
  }
  const link = (label, href) => {
    const a = document.createElement('a');
    a.className = 'pw-link';
    a.href = href;
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
    a.append(el('span', '', label), el('span', 'pw-link-arrow', '↗'));
    return settingRow(label, a);
  };
  if (d.kind === 'craft' && d.app.website) rows.push(link(t('plugins.website', null, 'Website'), d.app.website));
  if (d.kind === 'craft' && d.app.repo) rows.push(link(t('plugins.source', null, 'Source code'), d.app.repo));
  if (removable(d)) {
    rows.push(settingRow(t('plugins.remove', { name: d.name }, `Remove ${d.name}`), button({
      label: t('plugins.removeShort', null, 'Remove'), icon: 'ui/trash', variant: 'ghost', size: 'sm', className: 'pw-remove',
      onClick: () => void askRemove(d),
    }), t('plugins.removeHint', null, 'Its saved data is kept.')));
  }
  if (rows.length) {
    body.appendChild(sectionLine(t('plugins.settingsSection', null, 'Settings')));
    body.appendChild(box(rows));
  }
}

/* ── Activity ───────────────────────────────────────────────── */

function renderActivity(body) {
  const big = el('div', 'pw-big');
  big.append(el('span', '', t('plugins.installActivity', null, 'Install activity')),
    eyebrow(t('plugins.subtitleActivity', null, 'Every install, update and removal, newest last.')));
  body.appendChild(big);
  const log = el('div', 'pw-log');
  log.appendChild(el('div', 'pw-log-note', t('plugins.activityLoading', null, 'Loading…')));
  body.appendChild(log);
  void refreshActivity(log);
  // The system's own updates (the Updates plugin's history), when it is there.
  const sys = el('div', 'pw-log pw-log--system');
  body.appendChild(sys);
  void systemHistory().then((rows) => {
    if (!rows.length || !sys.isConnected) return;
    sys.appendChild(eyebrow(t('plugin.updates.activity.system', null, 'System updates'), 'pw-log-head'));
    for (const r of rows) {
      const line = `${r.at || ''}  ${r.action}${r.manager ? ` · ${r.manager}` : ''}${r.detail ? ` — ${r.detail}` : ''}`;
      sys.appendChild(el('div', `pw-log-line is-${r.status === 'ok' ? 'ok' : 'error'}`, line));
    }
  });
}

async function refreshActivity(log) {
  const note = (text) => { log.textContent = ''; log.appendChild(el('div', 'pw-log-note', text)); };
  try {
    const res = await fetch('/api/plugins/install.log', { headers: authHeaders() });
    if (!res.ok) { note(t('plugins.activityUnavailable', null, 'Activity unavailable.')); return; }
    const text = (await res.text()).trim();
    if (!text) { note(t('plugins.activityEmpty', null, 'No install events yet.')); return; }
    log.textContent = '';
    for (const line of text.split('\n').slice(-80)) {
      let cls = 'ok';
      if (/reject|failed|missing/i.test(line)) cls = 'error';
      else if (/deactivate|uninstall/i.test(line)) cls = 'warn';
      log.appendChild(el('div', `pw-log-line is-${cls}`, line));
    }
  } catch (_) {
    note(t('plugins.activityUnavailable', null, 'Activity unavailable.'));
  }
}

/* ── Search ─────────────────────────────────────────────────── */

function renderSearch(body) {
  const q = query.trim().toLowerCase();
  if (!q) {
    renderTab(body);
    return;
  }
  const match = (...f) => f.filter(Boolean).some((s) => String(s).toLowerCase().includes(q));
  const craftIds = new Set(storeApps().map((a) => a.id));
  const appNames = new Set(catalogApps().map((a) => a.name));
  const items = [
    ...catalogApps().filter((a) => match(a.name, a.description, a.summary, a.category, categoryLabel(categoryOf(a)))).map((a) => describe('app', a.name)),
    ...storeApps().filter((a) => match(a.name, a.id, a.tagline, a.publisher)).map((a) => describe('craft', a.id)),
    ...plugins.filter((p) => !craftIds.has(p.name) && !appNames.has(p.name) && match(p.name, p.description, p.summary, categoryOf(p)))
      .map((p) => describe('plugin', p.name)),
  ].filter(Boolean);
  const big = el('div', 'pw-big');
  big.append(el('span', '', `“${query.trim()}”`), eyebrow(t('plugins.searchCount', { count: items.length }, `${items.length} found`)));
  body.appendChild(big);
  body.appendChild(items.length ? cards(items) : emptyBox({
    icon: 'ui/search',
    title: t('plugins.noMatch', null, 'No matching plugins'),
    body: t('plugins.noMatchBody', null, 'Try a different search or category.'),
  }));
}

/* ── Pages and tabs ─────────────────────────────────────────── */

function openPage(page) {
  pages.push(page);
  if (!releaseBack) releaseBack = pushBack(() => { popPage(); return true; });
  revealNext = true;
  refs.body.scrollTop = 0;
  render();
}

function popPage() {
  pages.pop();
  if (!pages.length) { releaseBack?.(); releaseBack = null; }
  revealNext = true;
  render();
}

function closePages() {
  pages = [];
  releaseBack?.();
  releaseBack = null;
}

function renderTab(body) {
  if (tab === 'installed') renderInstalled(body);
  else if (tab === 'updates') renderUpdates(body);
  else renderExplore(body);
}

function renderBody() {
  const body = refs.col;
  body.textContent = '';
  const page = pages[pages.length - 1];
  refs.col.dataset.page = page ? page.page : tab;
  if (page?.page === 'app') renderApp(body, page);
  else if (page?.page === 'category') renderCategory(body, page.cat);
  else if (page?.page === 'craft') renderCraft(body);
  else if (page?.page === 'activity') renderActivity(body);
  else if (searching && query.trim()) renderSearch(body);
  else renderTab(body);
}

function renderBar() {
  const deep = pages.length > 0;
  refs.back.hidden = !deep;
  refs.searchBtn.hidden = deep || searching;
  refs.search.hidden = !searching || deep;
  refs.tabs.hidden = searching && !deep;
  if (refs.tabs.value !== tab) refs.tabs.setValue(tab, { silent: true });
  const n = updateCount();
  refs.tabs.setBadge('updates', n || '');
}

/**
 * What the page shows, minus the download percentages: when only those
 * moved (the catalogue is polled while something downloads), the rows are
 * patched in place instead of rebuilt.
 */
function signature() {
  return JSON.stringify([
    tab, pages, searching, query,
    storeSnapshot() ? storeApps().map((a) => [a.id, a.state, a.installed_version, a.latest_version,
      a.update_available, a.mcp_pending, a.mcp_enabled, a.mcp_installed, a.waiting_for_network, a.error])
      : storeLoadFailed(),
    pluginsLoaded, plugins.map((p) => `${p.name}@${p.version}`), [...activeSet].sort(),
    catalogFailed, catalog?.error || '',
    catalogApps().map((a) => [a.name, a.state, a.installed_version, a.version, a.update_available, a.error,
      a.description, (a.changes || []).length, (a.screenshots || []).length]),
    [...shotReady.keys()].length,
    tab === 'updates' || pages.some((p) => p.page === 'activity') ? systemSignature() : '',
  ]);
}

/** Patch the download progress where it is shown. */
function patchProgress() {
  const busyNow = [
    ...catalogApps().filter(catalogBusy).map((a) => describe('app', a.name)),
    ...storeApps().filter(craftAppBusy).map((a) => describe('craft', a.id)),
  ].filter(Boolean);
  for (const d of busyNow) {
    const key = CSS.escape(`${d.kind}:${d.id}`);
    refs.root.querySelectorAll(`[data-key="${key}"]`).forEach((r) => {
      r.style.setProperty('--p', String(progressOf(d)));
      r.querySelector('.pw-ring')?.style.setProperty('--p', String(progressOf(d)));
      const sm = r.querySelector('.pw-sm');
      if (sm) sm.textContent = stateText(d);
    });
    const page = pages[pages.length - 1];
    if (page?.page === 'app' && page.kind === d.kind && page.id === d.id) {
      const bar = refs.col.querySelector('.pw-progress');
      bar?.style.setProperty('--p', String(progressOf(d)));
      const text = bar?.querySelector('.pw-progress-text');
      if (text) text.textContent = stateText(d);
    }
  }
}

function render() {
  if (!refs) return;
  renderBar();
  const sig = signature();
  if (sig === lastSignature) {
    patchProgress();
    scheduleStorePoll();
    return;
  }
  lastSignature = sig;
  renderBody();
  if (revealNext) {
    revealNext = false;
    void listReveal([...refs.col.children]);
  }
  reportFinishedInstalls(storeApps());
  reportFinishedCatalogInstalls();
  scheduleStorePoll();
}

function reportFinishedCatalogInstalls() {
  const busyNow = new Set(catalogApps().filter(catalogBusy).map((a) => a.name));
  const finished = [...catalogBusySeen].filter((name) => !busyNow.has(name));
  catalogBusySeen = busyNow;
  const done = finished.filter((name) => catalogApp(name)?.installed_version);
  if (done.length) notifyPluginsChanged(done.length === 1 ? done[0] : undefined);
}

function reportFinishedInstalls(apps) {
  const busyNow = new Set(apps.filter(craftAppBusy).map((app) => app.id));
  const finished = [...storeBusySeen].filter((id) => !busyNow.has(id));
  storeBusySeen = busyNow;
  if (finished.some((id) => apps.find((app) => app.id === id)?.installed_version)) notifyPluginsChanged();
}

function scheduleStorePoll() {
  if (storePollTimer) {
    clearTimeout(storePollTimer);
    storePollTimer = null;
  }
  if (!refs) return;
  const storeBusyNow = storeApps().some(craftAppBusy) || storeSnapshot()?.refreshing;
  const catalogBusyNow = catalogApps().some(catalogBusy) || catalog?.refreshing || (!catalog && !catalogFailed);
  if (!storeBusyNow && !catalogBusyNow) return;
  storePollTimer = setTimeout(() => {
    storePollTimer = null;
    if (catalogBusyNow) void loadCatalog();
    if (storeBusyNow) void loadStoreAndRender();
  }, 900);
}

/* ── Install from a file ────────────────────────────────────── */

async function uploadArchive(file) {
  if (busy || !file || !refs) return;
  if (!/\.(zip|tar\.gz|tgz)$/i.test(file.name)) {
    toast(t('plugins.badArchive', null, 'File must be .zip or .tar.gz'), { type: 'error' });
    return;
  }
  busy = true;
  try {
    const form = new FormData();
    form.append('file', file);
    const res = await apiFetch('/api/plugins/install', { method: 'POST', body: form });
    toast(t('plugins.installed', { name: res?.data?.installed || 'plugin' }, `Installed: ${res?.data?.installed || 'plugin'}`));
    notifyPluginsChanged(res?.data?.installed);
  } catch (e) {
    toast(e.message || t('plugins.installFailed', null, 'Install failed'), { type: 'error' });
  } finally {
    busy = false;
  }
}

async function chooseArchive() {
  const [file] = await pickFiles({ accept: '.zip,.tar.gz,.tgz,application/zip,application/gzip' });
  if (file) void uploadArchive(file);
}

/* ── Surface ────────────────────────────────────────────────── */

function closeSearch() {
  searching = false;
  query = '';
  const input = refs.search.querySelector('input');
  if (input) input.value = '';
}

function setTab(next) {
  const id = SECTION_ALIASES[next] || next;
  if (!TABS.includes(id)) return;
  revealNext = true;
  tab = id;
  closePages();
  if (searching) closeSearch();
  if (next === 'activity') openPage({ page: 'activity' });
  else if (next === 'craft') openPage({ page: 'craft' });
  window.dispatchEvent(new CustomEvent('touchbar:refresh'));
  refs.body.scrollTop = 0;
  render();
  if (id === 'installed') { void loadPlugins(); void loadCatalog(); }
  else if (id === 'explore') { void loadCatalog(); void loadPlugins(); void loadStoreAndRender(); }
  else { void loadStoreAndRender(); void loadCatalog(); void loadSystemUpdates(); }
}

function tabLabel(id) {
  return {
    explore: t('plugins.tabExplore', null, 'Explore'),
    installed: t('plugins.tabInstalled', null, 'Installed'),
    updates: t('plugins.tabUpdates', null, 'Updates'),
  }[id];
}

function windowMenu(anchor) {
  const r = anchor.getBoundingClientRect();
  openContextMenu(pluginsContextMenu(), r.left, r.bottom + 4);
}

function mountPlugins() {
  if (tileEl) return tileEl;

  tileEl = el('section', 'tile plugins-tile');
  tileEl.dataset.plugin = PLUGINS_WINDOW;

  // The window bar (merged into the core title row): Back or search on the
  // left, the three views in the middle, the menu on the right.
  const bar = el('div', 'pw-chrome');
  bar.dataset.windowBar = '';
  const start = el('div', 'pw-chrome-start');
  const back = iconButton({ icon: 'ui/chevron-left', label: t('plugins.back', null, 'Back'), variant: 'quiet', onClick: () => popPage() });
  const searchBtn = iconButton({
    icon: 'ui/search', label: t('plugins.search', null, 'Search'), variant: 'quiet',
    onClick: () => {
      searching = true;
      render();
      refs.search.querySelector('input')?.focus();
    },
  });
  const search = searchBar({
    placeholder: t('plugins.searchStore', null, 'Search apps and plugins'),
    onInput: (value) => { query = value; revealNext = true; render(); },
  });
  search.classList.add('pw-search');
  on(search, 'keydown', (e) => {
    if (e.key === 'Escape') { e.stopPropagation(); closeSearch(); render(); }
  });
  on(search, 'focusout', () => {
    setTimeout(() => {
      if (refs && searching && !query.trim() && !refs.search.contains(document.activeElement)) { closeSearch(); render(); }
    }, 120);
  });
  start.append(back, searchBtn, search);
  const tabs = segmented({
    label: t('hud.plugins', null, 'Plugins'),
    options: TABS.map((id) => ({
      value: id,
      label: tabLabel(id),
      icon: { explore: 'ui/star', installed: 'ui/grid', updates: 'ui/download' }[id],
    })),
    value: tab,
    onChange: (id) => setTab(id),
  });
  tabs.classList.add('pw-tabs');
  const end = el('div', 'pw-chrome-end');
  const menu = iconButton({ icon: 'ui/more', label: t('common.more', null, 'More'), variant: 'quiet' });
  menu.addEventListener('click', () => windowMenu(menu));
  end.appendChild(menu);
  bar.append(start, tabs, end);

  const body = el('main', 'pw-body');
  const col = el('div', 'pw-col');
  body.appendChild(col);
  const root = el('div', 'pw-window');
  root.appendChild(body);
  tileEl.append(bar, root);

  // A finger pulls the page down to look again.
  cleanups.push(pullRefresh(body, () => Promise.all([loadPlugins(true), loadStoreAndRender(), loadCatalog({ refresh: true })])));
  cleanups.push(() => tabs.destroy?.());

  refs = { root, body, col, back, searchBtn, search, tabs };

  // Drag a plugin archive anywhere over the window to install it.
  ['dragenter', 'dragover'].forEach((evt) => on(tileEl, evt, (e) => {
    if (![...(e.dataTransfer?.types || [])].includes('Files')) return;
    e.preventDefault();
    e.stopPropagation();
    root.classList.add('is-dragging');
  }));
  ['dragleave', 'drop'].forEach((evt) => on(tileEl, evt, (e) => {
    e.preventDefault();
    e.stopPropagation();
    root.classList.remove('is-dragging');
  }));
  on(tileEl, 'drop', (e) => {
    const f = e.dataTransfer?.files?.[0];
    if (f) void uploadArchive(f);
  });
  on(window, 'plugins:changed', () => { void loadPlugins(true); void loadStoreAndRender(); void loadCatalog(); });
  on(window, 'craft-store:changed', () => render());
  cleanups.push(() => {
    if (storePollTimer) clearTimeout(storePollTimer);
    storePollTimer = null;
  });

  storeBusySeen = new Set(storeApps().filter(craftAppBusy).map((app) => app.id));
  revealNext = true;
  render();
  void loadPlugins();
  void loadStoreAndRender();
  void loadCatalog();
  // The system's updates: a change repaints the window; the running job's
  // progress patches its own numbers and only the tab badge is refreshed.
  onSystemUpdatesChange((kind) => {
    if (!refs) return;
    if (kind === 'progress') { renderBar(); return; }
    render();
  });
  cleanups.push(() => onSystemUpdatesChange(null));
  void loadSystemUpdates();
  return tileEl;
}

function unmountPlugins() {
  for (const dispose of cleanups) {
    try { dispose(); } catch (_) { /* ignore */ }
  }
  cleanups = [];
  closePages();
  tileEl?.remove();
  tileEl = null;
  refs = null;
  searching = false;
  query = '';
  lastSignature = '';
}

export function getPluginsElement() {
  return tileEl;
}

export function pluginsContextMenu() {
  return [
    {
      type: 'item',
      label: t('plugins.installFromFile', null, 'Install from a file'),
      icon: 'ui/upload',
      onClick: () => void chooseArchive(),
    },
    {
      type: 'item',
      label: t('plugins.installActivity', null, 'Install activity'),
      icon: 'ui/history',
      onClick: () => { if (refs) openPage({ page: 'activity' }); },
    },
    {
      type: 'item',
      label: t('plugins.refresh', null, 'Refresh'),
      icon: 'ui/refresh',
      onClick: () => {
        void loadPlugins(true);
        void loadCatalog({ refresh: true });
        void refreshStore().catch(() => {}).then(() => render());
      },
    },
  ];
}

export default {
  name: PLUGINS_WINDOW,
  icon: 'apps/plugins',
  mount: mountPlugins,
  unmount: unmountPlugins,
  getElement: getPluginsElement,
  contextMenu: pluginsContextMenu,
  // `openCoreWindowSection('plugins', 'updates')`: the top bar's update chip.
  selectSection: (id) => setTab(id),
  // The Touch Bar: the window's views, then what its menu offers.
  touchBar: () => [
    ...TABS.map((id) => ({
      id,
      label: tabLabel(id),
      active: id === tab,
      showLabel: true,
      onClick: () => setTab(id),
    })),
    ...pluginsContextMenu().filter((entry) => entry?.type === 'item' || entry?.label),
  ],
};
