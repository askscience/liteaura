/**
 * launcher.js — the plugin launcher (three-finger swipe down).
 *
 * Every installed plugin, plus the recent files and (opt-in) the open
 * windows, in one of four layouts the user picks in Settings → Appearance
 * (`getLauncher().style`, mirrored on `html[data-launcher-style]`):
 *
 *   grid    — the full-screen icon grid on the theme's frosted glass, with a
 *             search field and a strip of recent files above it;
 *   sheet   — a window-like sheet hanging from the top bar: recent files on
 *             the left, the plugins by category on the right;
 *   command — a dark palette born from the bar, keyboard first: one filtered
 *             list of recent files and plugins;
 *   mosaic  — a bento: recent files as tiles with their previews, then every
 *             plugin in a compact band.
 *
 * Recent files come from the Files plugin (`GET /api/files/recent`, the same
 * list as its "Recent" place) and are drawn with Files' own thumbnails
 * (`renderFileThumb`), so the launcher shows nothing Files would not. Window
 * previews are off by default (the overview already shows every window);
 * when on, each open window is cloned into a scaled, inert copy.
 *
 * The whole launcher is one progress value (0 = hidden, 1 = open): a swipe
 * pulls it in with the fingers and a release completes or springs back
 * (`launcherTransition`). The CSS reads `--launcher-p` / `--launcher-over` and
 * `html[data-launcher="opening|open|closing"]`; every revealing element (.rv)
 * carries a delay `--d` and derives its own progress from `--launcher-p`, so
 * a cascade is a pure function of the finger position. The motion language
 * (`html[data-motion]`) decides how things arrive (css/launcher.css).
 *
 * The gesture is recognised natively (crates/liteaura/src/gestures.rs) and mapped
 * by gestures.js; Escape, an upward swipe and a click on the frosted desktop
 * all dismiss. Typing searches; arrows + Enter pick.
 */
import { apiFetch } from './api.js';
import { phoneWidgetsElement, editWidgets } from './widgets/widgetHost.js';
import { createTransition, clamp01 } from './gestureTransition.js';
import { refreshActivePlugins, refreshPluginCatalog } from './activePlugins.js';
import { pluginIconEl } from './pluginIcon.js';
import { effectiveLauncher as getLauncher, getSearchSettings } from './preferences.js';
import { openPluginWith } from './pluginNotify.js';
import { pluginForFile, openWithPlugin } from './files.js';
import { openCoreWindow, openCoreWindowSection } from './tiles.js';
import { setIcon, emptyState, iconButton, rescopeIcons } from '../ui/index.js';
import { t } from './i18n.js';
import { pluginName } from './pluginName.js';

/** How many recent files each layout shows. */
const RECENT_COUNT = { grid: 6, sheet: 5, command: 5, mosaic: 4 };
/** Recent files are re-read at most this often while the launcher is used. */
const RECENT_TTL = 15_000;

let panel = null;
let body = null;
let open = false;
/** On screen (opening, open or closing). */
let staged = false;
let running = null;
let active = new Set();
let plugins = [];
let recents = [];
let recentsAt = 0;
let query = '';
/** Keys were typed before the search field was built (see onKey). */
let typedEarly = false;
/** The last rendered data, so a refresh that changed nothing keeps the DOM. */
let signature = '';
/** The Files module (for its thumbnails), once loaded. */
let filesModule = null;
let launching = false;
/** The catalog has been read at least once (no "no plugins" flash before). */
let loaded = false;
/** The desktop search's answer for `found.q` (files, notes, mail…). */
/** Nothing found (yet). `settings` are the Settings entries that match. */
const NOTHING = Object.freeze({ q: '', hits: [], settings: [], indexing: false });
let found = NOTHING;
let searchTimer = 0;
let searchSeq = 0;
/** The desktop search starts at this many characters. */
const SEARCH_MIN = 2;
const SEARCH_DEBOUNCE = 160;

/* ── Small helpers ───────────────────────────────────────────── */

function label(name) {
  return pluginName(name);
}

function h(tag, className = '', text = null) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text != null) node.textContent = text;
  return node;
}

function glyph(name, size = 16, className = 'launcher-glyph') {
  const span = h('span', className);
  span.setAttribute('aria-hidden', 'true');
  void setIcon(span, name, { size });
  return span;
}

/** Mark `node` as revealing at delay `d` (0..1) of the entrance. */
function rv(node, d) {
  node.classList.add('rv');
  node.style.setProperty('--d', Math.min(1, Math.max(0, d)).toFixed(3));
  return node;
}

const norm = (s) => String(s || '').normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase();

function relativeTime(seconds) {
  if (!seconds) return '';
  const date = new Date(seconds * 1000);
  const now = new Date();
  const day = 86_400_000;
  const startOf = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((startOf(now) - startOf(date)) / day);
  const time = date.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  if (days <= 0) return t('launcher.today', { time }, `Today · ${time}`);
  if (days === 1) return t('launcher.yesterday', null, 'Yesterday');
  return date.toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
}

/** The app a recent file opens in: its own app, else Files (quick look). */
function openerOf(entry) {
  return pluginForFile(entry.name) || 'files';
}

/* ── Data ────────────────────────────────────────────────────── */

function hasFiles() {
  return plugins.some((p) => p.name === 'files');
}

async function loadFilesModule() {
  if (filesModule) return filesModule;
  const meta = plugins.find((p) => p.name === 'files');
  if (!meta) return null;
  try {
    // The very URL tiles.js imports (version included), so this is the same
    // module instance as the Files window and shares its thumbnail caches.
    const url = new URL('../plugins/files/plugin.js', import.meta.url);
    if (meta.version) url.searchParams.set('v', meta.version);
    filesModule = await import(url.href);
  } catch (_) {
    filesModule = null;
  }
  return filesModule;
}

async function loadRecents(force = false) {
  const prefs = getLauncher();
  if (!prefs.recents || !hasFiles()) {
    recents = [];
    return;
  }
  if (!force && Date.now() - recentsAt < RECENT_TTL) return;
  try {
    const res = await apiFetch('/api/files/recent?limit=8', { authRedirect: false });
    recents = res?.data?.entries || [];
    recentsAt = Date.now();
  } catch (_) {
    // Keep the last list on a transient error.
  }
}

async function refresh(force = false) {
  try {
    const [list, activeNames] = await Promise.all([
      refreshPluginCatalog({ force }),
      refreshActivePlugins({ force }),
    ]);
    plugins = list || [];
    active = new Set(activeNames || []);
    loaded = true;
  } catch (_) {
    // Keep the last known list on a transient error.
  }
  await Promise.all([loadRecents(force), getLauncher().recents ? loadFilesModule() : null]);
  if (staged) render();
}

/* ── Picking ─────────────────────────────────────────────────── */

async function choosePlugin(name) {
  if (active.has(name)) {
    window.dispatchEvent(new CustomEvent('plugin:focus', { detail: { name } }));
    return;
  }
  try {
    await apiFetch('/api/plugins/activate', {
      method: 'POST',
      body: JSON.stringify({ name }),
    });
  } catch (err) {
    window.dispatchEvent(new CustomEvent('app:toast', {
      detail: {
        message: err.message || t('launcher.activateFailed', { name: label(name) },
          `Could not activate ${label(name)}`),
        type: 'error',
      },
    }));
    return;
  }
  // The same signal the tray and the Plugins page send, so the desktop mounts
  // the new window; `opened` makes it come to the front.
  localStorage.setItem('plugins.changed', String(Date.now()));
  window.dispatchEvent(new CustomEvent('plugins:changed', { detail: { opened: name } }));
}

function chooseRecent(entry) {
  const plugin = openerOf(entry);
  const file = { path: entry.path, name: entry.name };
  // The opener may not be installed: Files shows the file instead.
  void openWithPlugin({ plugin, ...file }).then((ok) => {
    if (!ok && plugin !== 'files') void openWithPlugin({ plugin: 'files', ...file });
  });
}

/** Run the picked item: it swells towards the user, then the launcher goes. */
function pick(item) {
  if (!item || launching) return;
  const { plugin, path, window: win, result, setting } = item.dataset;
  const hit = result != null ? found.hits[Number(result)] : null;
  const pref = setting != null ? found.settings[Number(setting)] : null;
  const entry = path && !hit ? recents.find((r) => r.path === path) : null;
  const swell = !hit && !pref && !(plugin && active.has(plugin)) && !win;
  launching = true;
  if (swell) {
    panel.classList.add('is-launching');
    item.classList.add('is-launch');
  }
  const go = () => {
    if (hit) openHit(hit);
    else if (pref) void openSetting(pref);
    else if (win) window.dispatchEvent(new CustomEvent('plugin:focus', { detail: { name: win } }));
    else if (entry) chooseRecent(entry);
    else if (plugin) void choosePlugin(plugin);
    closeLauncher();
  };
  if (swell) setTimeout(go, 180);
  else go();
}

/* ── Desktop search ──────────────────────────────────────────────
   Typing filters the plugins at once; from SEARCH_MIN characters the
   server answers too: the settings whose name matches (GET
   /api/settings/search, always) and the home's files and what the plugins
   offer (GET /api/search/local, within what Settings > Search allows). The
   answers fill each layout's results block, the settings first, then one
   group per place the rest comes from. */

function scheduleSearch() {
  clearTimeout(searchTimer);
  const q = query.trim();
  if (q.length < SEARCH_MIN) {
    searchSeq += 1;
    if (found.hits.length || found.settings.length || found.q) {
      found = NOTHING;
      renderResults();
    }
    return;
  }
  searchTimer = setTimeout(() => void runSearch(q), SEARCH_DEBOUNCE);
}

/** The Settings sections this desktop shows (the Touch Bar's only with one). */
function settingShown(hit) {
  return hit.section !== 'touchbar' || document.documentElement.dataset.touchbarHost === '1';
}

async function runSearch(q) {
  const seq = ++searchSeq;
  const enc = encodeURIComponent(q);
  const local = getSearchSettings().enabled
    ? apiFetch(`/api/search/local?q=${enc}`, { authRedirect: false })
    : Promise.resolve(null);
  const [res, set] = await Promise.allSettled([
    local,
    apiFetch(`/api/settings/search?q=${enc}`, { authRedirect: false }),
  ]);
  if (seq !== searchSeq || !staged) return;
  const data = res.status === 'fulfilled' ? res.value?.data : null;
  const settings = set.status === 'fulfilled' && Array.isArray(set.value?.data?.hits) ? set.value.data.hits : [];
  found = {
    q,
    hits: Array.isArray(data?.hits) ? data.hits : [],
    settings: settings.filter(settingShown),
    indexing: !!data?.indexing,
  };
  renderResults();
  // The first search of a session starts the index: ask again once it may
  // have something.
  if (found.indexing && !found.hits.length) {
    searchTimer = setTimeout(() => { if (query.trim() === q) void runSearch(q); }, 1500);
  }
}

function sourceLabel(source) {
  if (source === 'files') return t('launcher.files', null, 'Files');
  return label(source);
}

/** A passage with the matched words (between \u0002 and \u0003) marked. */
function snippetEl(text) {
  const span = h('span', 'launcher-snippet');
  const parts = String(text).split(/([\u0002\u0003])/);
  let mark = null;
  for (const part of parts) {
    if (part === '\u0002') { mark = h('mark'); continue; }
    if (part === '\u0003') { if (mark) span.append(mark); mark = null; continue; }
    if (!part) continue;
    if (mark) mark.append(part); else span.append(part);
  }
  if (mark) span.append(mark);
  return span;
}

/** Does the title hold every word typed (as a word start)? */
function titleHasQuery(title) {
  const words = norm(query.trim()).split(/\s+/).filter(Boolean);
  const inTitle = norm(String(title || '')).split(/[^\p{L}\p{N}]+/u);
  return words.length > 0 && words.every((w) => inTitle.some((t) => t.startsWith(w)));
}

/** File kinds a card can show a picture of (Files draws it). */
const PREVIEW_EXT = {
  is_image: /\.(jpe?g|png|gif|webp|avif|bmp|heic|svg)$/i,
  is_video: /\.(mp4|m4v|mkv|webm|mov|avi|ogv)$/i,
  is_pdf: /\.pdf$/i,
  is_office: /\.(docx?|odt|rtf|xlsx?|ods|csv|pptx?|odp)$/i,
  is_text: /\.(txt|md|markdown|log|json|ya?ml|toml|ini|conf|csv|tsv|js|mjs|ts|py|rs|go|c|h|cpp|java|sh|css|html?)$/i,
};

/** The Files entry a file hit stands for (what renderFileThumb reads). */
function fileEntry(hit) {
  const args = (hit.open && typeof hit.open === 'object') ? hit.open : {};
  const path = args.path || hit.key;
  const name = args.name || hit.title;
  const entry = { path, name, kind: hit.kind === 'folder' ? 'dir' : 'file' };
  for (const [flag, re] of Object.entries(PREVIEW_EXT)) if (re.test(name)) entry[flag] = true;
  return entry;
}

/** When a hit was made or changed, short; `stamp` is seconds (or ms). */
function hitTime(stamp) {
  const n = Number(stamp) || 0;
  if (n <= 0) return '';
  return relativeTime(n > 1e12 ? Math.round(n / 1000) : n);
}

/**
 * A search result as a card: a picture on top for what has one (photos,
 * videos, PDFs, documents: Files draws them), then where it comes from and
 * when, the title, and the passage that matched.
 */
function resultItem(hit, index) {
  const isFile = hit.source === 'files';
  const entry = isFile ? fileEntry(hit) : null;
  const visual = isFile && entry.kind === 'file' && (entry.is_image || entry.is_video || entry.is_pdf || entry.is_office);
  const btn = h('button', `launcher-pick launcher-result launcher-card${visual ? ' has-media' : ''}`);
  btn.type = 'button';
  btn.dataset.result = String(index);
  btn.title = hit.subtitle ? `${hit.title} · ${hit.subtitle}` : hit.title;
  const app = isFile ? (entry.kind === 'dir' ? 'files' : (pluginForFile(hit.title) || 'files')) : hit.source;
  if (visual) {
    const media = h('span', 'launcher-card-media launcher-thumb');
    if (filesModule?.renderFileThumb) {
      try { filesModule.renderFileThumb(media, entry); } catch (_) { media.appendChild(pluginIconEl(app, { size: 32, fallback: 'ui/file' })); }
    } else {
      media.appendChild(pluginIconEl(app, { size: 32, fallback: 'ui/file' }));
    }
    btn.append(media);
  } else {
    // Only the palette's rows show it (css): they line up with the files.
    const lead = h('span', 'launcher-card-lead launcher-thumb');
    lead.appendChild(entry?.kind === 'dir' ? glyph('ui/folder', 22) : pluginIconEl(app, { size: 24, fallback: isFile ? 'ui/file' : 'ui/puzzle' }));
    btn.append(lead);
  }
  const card = h('span', 'launcher-card-body');
  const src = h('span', 'launcher-card-src launcher-mono');
  const where = isFile ? (hit.subtitle || sourceLabel('files')) : sourceLabel(hit.source);
  src.append(
    entry?.kind === 'dir' ? glyph('ui/folder', 14) : pluginIconEl(app, { size: 14, fallback: isFile ? 'ui/file' : 'ui/puzzle' }),
    h('span', 'launcher-card-where', where),
  );
  const when = hitTime(hit.stamp);
  if (when) src.append(h('span', 'launcher-card-when', when));
  card.append(src, h('b', 'launcher-card-title', hit.title));
  // A passage helps when the words matched somewhere else than the title;
  // when the title already shows them, the subtitle (a date, a sender) says more.
  if (hit.snippet && !titleHasQuery(hit.title)) card.append(snippetEl(hit.snippet));
  else if (hit.subtitle && !isFile) card.append(h('span', 'launcher-snippet', hit.subtitle));
  btn.append(card);
  return btn;
}

/** A setting found: its section's glyph, where it is, and its name. */
function settingItem(hit, index) {
  const btn = h('button', 'launcher-pick launcher-result launcher-card launcher-setting');
  btn.type = 'button';
  btn.dataset.setting = String(index);
  btn.title = `${hit.title} · ${hit.path}`;
  // Only the palette's rows show it (css), like the files'.
  const lead = h('span', 'launcher-card-lead launcher-thumb');
  lead.appendChild(glyph(hit.icon || 'ui/settings', 22));
  const card = h('span', 'launcher-card-body');
  const src = h('span', 'launcher-card-src launcher-mono');
  src.append(glyph(hit.icon || 'ui/settings', 14), h('span', 'launcher-card-where', hit.path));
  card.append(src, h('b', 'launcher-card-title', hit.title));
  btn.append(lead, card);
  return btn;
}

/** Open Settings on a setting found: its section, and the field itself
 *  brought into view and marked for a moment. */
async function openSetting(hit) {
  await openCoreWindowSection('settings', hit.section);
  if (!hit.key) return;
  const settings = await import('./settingsWindow.js');
  settings.revealSetting(hit.section, t(hit.key));
}

/** Fill every results block of the current layout: the settings found,
 *  then one group of cards per place the other answers come from. */
function renderResults() {
  if (!body) return;
  const blocks = body.querySelectorAll('.launcher-results');
  const q = query.trim();
  const live = q.length >= SEARCH_MIN && found.q === q;
  if (live && found.hits.some((hit) => hit.source === 'files') && !filesModule) {
    // The pictures come from Files: draw again once its module is here.
    void loadFilesModule().then((mod) => { if (mod && found.q === query.trim()) renderResults(); });
  }
  for (const block of blocks) {
    block.textContent = '';
    if (!live || (!found.hits.length && !found.settings.length && !found.indexing)) {
      block.classList.add('hidden');
      continue;
    }
    block.classList.remove('hidden');
    if (found.settings.length) {
      block.append(sectionHead(t('settings.rail.title', null, 'Settings'), found.settings.length));
      const cards = h('div', 'launcher-cards');
      found.settings.forEach((hit, i) => cards.append(settingItem(hit, i)));
      block.append(cards);
    }
    const groups = new Map();
    found.hits.forEach((hit, i) => {
      if (!groups.has(hit.source)) groups.set(hit.source, []);
      groups.get(hit.source).push([hit, i]);
    });
    for (const [source, list] of groups) {
      block.append(sectionHead(sourceLabel(source), list.length));
      const cards = h('div', 'launcher-cards');
      for (const [hit, i] of list) cards.append(resultItem(hit, i));
      block.append(cards);
    }
    if (found.indexing && !found.hits.length) {
      block.append(h('p', 'launcher-results-note launcher-mono', t('launcher.indexing', null, 'Indexing your files…')));
    }
  }
  filter();
}

/** Open a search result where it belongs. */
function openHit(hit) {
  const args = (hit.open && typeof hit.open === 'object') ? hit.open : {};
  if (hit.source === 'files') {
    const file = { path: args.path || hit.key, name: args.name || hit.title };
    if (args.dir || hit.kind === 'folder') {
      void openWithPlugin({ plugin: 'files', ...file, dir: true });
      return;
    }
    chooseRecent(file);
    return;
  }
  void openPluginWith(hit.source, args);
}

/* ── Building blocks ─────────────────────────────────────────── */

function searchField(placeholder) {
  const wrap = h('label', 'launcher-search');
  const input = h('input', 'launcher-search-input');
  input.type = 'search';
  input.autocomplete = 'off';
  input.spellcheck = false;
  input.placeholder = placeholder;
  input.value = query;
  input.setAttribute('aria-label', placeholder);
  input.addEventListener('input', () => {
    query = input.value;
    filter();
    scheduleSearch();
  });
  const count = h('span', 'launcher-search-count launcher-mono');
  wrap.append(glyph('ui/search', 16), input, count);
  return wrap;
}

function sectionHead(text, count = null, extra = null) {
  const head = h('div', 'launcher-section launcher-mono');
  head.append(h('span', '', text));
  if (extra) head.append(extra);
  if (count != null) head.append(h('span', 'launcher-section-count', String(count).padStart(2, '0')));
  return head;
}

function runDot() {
  const dot = h('i', 'launcher-run');
  dot.setAttribute('aria-hidden', 'true');
  return dot;
}

/* ── Badges: a count on an app's icon ──────────────────────────
   An app announces what waits for the user (unread mail, updates to
   install) with `window.dispatchEvent(new CustomEvent('plugin:badge',
   { detail: { name, count } }))`; the home screen's icon wears the count. */
const badges = new Map();

function badgeFor(name) {
  const count = badges.get(name) || 0;
  if (!count) return null;
  const badge = h('span', 'launcher-badge', count > 99 ? '99+' : String(count));
  badge.setAttribute('aria-label', t('launcher.badge', { count }, `${count} waiting`));
  return badge;
}

function paintBadge(btn) {
  btn.querySelector(':scope > .launcher-plugin-icon > .launcher-badge')?.remove();
  const badge = badgeFor(btn.dataset.plugin);
  if (badge) btn.querySelector(':scope > .launcher-plugin-icon')?.appendChild(badge);
}

/** A plugin, as a big icon (`tile`) or a row with its description (`row`). */
function pluginItem(p, variant, tileSize = 80) {
  const name = label(p.name);
  const isActive = active.has(p.name);
  const btn = h('button', `launcher-pick launcher-plugin launcher-plugin--${variant}`);
  btn.type = 'button';
  btn.dataset.plugin = p.name;
  btn.dataset.search = norm(`${p.name} ${name} ${p.description || ''} ${p.category || ''}`);
  btn.classList.toggle('is-active', isActive);
  btn.title = p.description || name;
  btn.setAttribute('aria-label', isActive
    ? t('launcher.openItem', { name }, `${name} (open)`)
    : name);
  const icon = h('span', 'launcher-plugin-icon');
  // A tile is the icon itself, at the full size of its box: no plate behind it.
  icon.appendChild(pluginIconEl(p.name, { size: variant === 'tile' ? tileSize : 26, fallback: 'ui/puzzle' }));
  const badge = badgeFor(p.name);
  if (badge) icon.appendChild(badge);
  if (variant === 'tile') {
    btn.append(icon, h('span', 'launcher-plugin-name', name), runDot());
  } else {
    const text = h('span', 'launcher-text');
    text.append(h('b', '', name), h('span', '', p.description || ''));
    btn.append(icon, text);
    if (isActive) btn.append(h('span', 'launcher-hint launcher-mono', t('launcher.running', null, 'Open')));
    btn.append(runDot());
  }
  return btn;
}

/** A recent file: its Files thumbnail, its name and where it opens. */
function recentItem(entry, variant) {
  const app = openerOf(entry);
  const btn = h('button', `launcher-pick launcher-recent launcher-recent--${variant}`);
  btn.type = 'button';
  btn.dataset.path = entry.path;
  btn.dataset.search = norm(`${entry.name} ${entry.path}`);
  btn.title = entry.path;
  const thumb = h('span', 'launcher-thumb');
  // A 44 px row cannot show a page: there, only photos and posters keep their
  // picture and everything else wears the app it opens in.
  const tiny = variant === 'row' && !entry.is_image && !entry.is_video;
  if (tiny) {
    thumb.appendChild(pluginIconEl(app, { size: 24, fallback: 'ui/file' }));
  } else if (filesModule?.renderFileThumb) {
    try { filesModule.renderFileThumb(thumb, entry); } catch (_) { thumb.appendChild(glyph('ui/file', 22)); }
  } else {
    thumb.appendChild(glyph('ui/file', 22));
  }
  const text = h('span', 'launcher-text');
  text.append(h('b', '', entry.name));
  const meta = h('span', 'launcher-recent-meta launcher-mono');
  meta.append(pluginIconEl(app, { size: 12, fallback: 'ui/folder' }), h('span', '', `${label(app)} · ${relativeTime(entry.modified)}`));
  text.append(meta);
  btn.append(thumb, text);
  return btn;
}

/**
 * An open window as an inert, scaled copy of its tile (`width` px wide). The
 * copy is the real DOM cloned once — canvases are repainted from the
 * originals, embedded pages (iframes, video) become a quiet placeholder.
 */
function windowItem(tile, width) {
  const name = tile.dataset.plugin;
  const btn = h('button', 'launcher-pick launcher-window');
  btn.type = 'button';
  btn.dataset.window = name;
  btn.dataset.search = norm(name);
  const frame = h('span', 'launcher-winprev');
  const W = tile.offsetWidth;
  const H = tile.offsetHeight;
  if (W > 0 && H > 0) {
    const k = width / W;
    frame.style.height = `${Math.round(Math.min(H * k, width * 0.75))}px`;
    const copy = rescopeIcons(tile.cloneNode(true));
    copy.classList.remove('hidden', 'tile--overview');
    copy.style.cssText = `position:absolute;left:0;top:0;margin:0;width:${W}px;height:${H}px;transform:scale(${k});transform-origin:0 0;pointer-events:none;`;
    copy.inert = true;
    copy.setAttribute('aria-hidden', 'true');
    const from = tile.querySelectorAll('canvas');
    copy.querySelectorAll('canvas').forEach((c, i) => {
      try { c.getContext('2d')?.drawImage(from[i], 0, 0); } catch (_) { /* tainted or lost */ }
    });
    const live = tile.querySelectorAll('iframe, video, embed, object');
    copy.querySelectorAll('iframe, video, embed, object').forEach((node, i) => {
      const ph = h('span', 'launcher-winprev-ph');
      ph.style.width = `${live[i]?.offsetWidth || 0}px`;
      ph.style.height = `${live[i]?.offsetHeight || 0}px`;
      node.replaceWith(ph);
    });
    frame.appendChild(copy);
  } else {
    frame.classList.add('is-empty');
    frame.style.height = `${Math.round(width * 0.6)}px`;
    frame.appendChild(pluginIconEl(name, { size: 36, fallback: 'ui/puzzle' }));
  }
  const cap = h('span', 'launcher-window-cap');
  cap.append(pluginIconEl(name, { size: 14, fallback: 'ui/puzzle' }), h('span', '', label(name)));
  btn.append(frame, cap);
  return btn;
}

/** Where a layout shows the desktop search's answers (filled by
 *  renderResults, hidden while there is nothing to show). */
function resultsBlock() {
  const block = h('div', 'launcher-results hidden');
  block.setAttribute('role', 'group');
  block.setAttribute('aria-label', t('launcher.results', null, 'Search results'));
  return block;
}

function openTiles() {
  return [...document.querySelectorAll('#tile-grid > .tile[data-plugin]')]
    .filter((tile) => tile.dataset.plugin);
}

function manageButton() {
  const btn = h('button', 'launcher-manage');
  btn.type = 'button';
  btn.append(h('span', '', t('launcher.manage', null, 'Manage')), glyph('ui/arrow-up', 14, 'launcher-manage-arrow'));
  btn.addEventListener('click', () => {
    closeLauncher();
    openCoreWindow('plugins');
  });
  return btn;
}

/* ── The four layouts ────────────────────────────────────────── */

function categoryOf(p) {
  return (p.category || '').trim() || t('plugins.categoryOther', null, 'Other');
}

/* ── The phone's home screen ─────────────────────────────────────
   The search stays on top of every page; under it two pages side by side,
   swiped like a phone's: Home (the user's widgets; recent files are a widget
   too, added only if wanted) and Apps
   (every plugin). Typing turns both into one list of answers: the apps
   whose name matches, then the search results as cards. */

/** The page the phone's home screen shows (0 Home, 1 Apps), kept across redraws. */
let phonePage = 0;

function isPhoneHome() {
  return isHome() && document.documentElement.dataset.phone === '1';
}

function buildPhoneHome(ctx) {
  const wrap = h('div', 'lp-wrap');
  const pages = h('div', 'lp-pages');
  const home = h('section', 'lp-page lp-page--home');
  home.setAttribute('aria-label', t('launcher.pageHome', null, 'Home'));
  // Without widgets the page offers to add some (CSS shows it only while
  // the widget block is empty).
  const addLabel = t('widgets.add', null, 'Add widgets');
  const empty = emptyState({
    icon: 'ui/grid',
    title: addLabel,
    action: iconButton({ icon: 'ui/plus', label: addLabel, onClick: () => editWidgets(true, { panel: true }) }),
  });
  empty.classList.add('lp-home-empty');
  home.append(phoneWidgetsElement(), empty);
  const apps = h('section', 'lp-page lp-page--apps');
  apps.setAttribute('aria-label', t('launcher.pageApps', null, 'Apps'));
  const grid = h('div', 'lg-grid');
  plugins.forEach((p, i) => grid.append(rv(pluginItem(p, 'tile'), 0.1 + (i % 12) * 0.03)));
  apps.append(h('div', 'launcher-section launcher-mono lp-apps-head', t('launcher.pageApps', null, 'Apps')), grid, resultsBlock());
  pages.append(home, apps);

  const dots = h('div', 'lp-dots');
  dots.setAttribute('role', 'tablist');
  [home, apps].forEach((page, i) => {
    const dot = h('button', 'lp-dot');
    dot.type = 'button';
    dot.setAttribute('role', 'tab');
    dot.setAttribute('aria-label', page.getAttribute('aria-label'));
    dot.addEventListener('click', () => pages.scrollTo({ left: i * pages.clientWidth, behavior: 'smooth' }));
    dots.append(dot);
  });
  const paintDots = () => {
    [...dots.children].forEach((d, i) => {
      d.classList.toggle('is-on', i === phonePage);
      d.setAttribute('aria-selected', String(i === phonePage));
    });
  };
  pages.addEventListener('scroll', () => {
    const w = pages.clientWidth || 1;
    const page = Math.round(pages.scrollLeft / w);
    if (page !== phonePage) { phonePage = page; paintDots(); }
  }, { passive: true });
  paintDots();
  // Back on the page it showed (no animation) once the pages have a width.
  requestAnimationFrame(() => { pages.scrollLeft = phonePage * pages.clientWidth; });

  wrap.append(rv(searchField(t('launcher.search', null, 'Search')), 0), pages, dots);
  return wrap;
}

function buildGrid(ctx) {
  if (isPhoneHome()) return buildPhoneHome(ctx);
  const wrap = h('div', 'lg-wrap');
  wrap.append(rv(searchField(t('launcher.search', null, 'Search')), 0), resultsBlock());
  if (ctx.windows.length) {
    const strip = h('div', 'launcher-strip lg-windows');
    ctx.windows.slice(0, 5).forEach((tile, i) => strip.append(rv(windowItem(tile, 200), 0.05 + i * 0.04)));
    wrap.append(rv(sectionHead(t('launcher.windows', null, 'Open windows'), ctx.windows.length), 0.04), strip);
  }
  if (ctx.recents.length) {
    const strip = h('div', 'launcher-strip lg-recents');
    ctx.recents.forEach((entry, i) => strip.append(rv(recentItem(entry, 'card'), 0.08 + i * 0.04)));
    wrap.append(rv(sectionHead(t('launcher.recents', null, 'Recent files')), 0.06), strip);
  }
  const grid = h('div', 'lg-grid');
  const cols = 7;
  const rows = Math.max(1, Math.ceil(plugins.length / cols));
  plugins.forEach((p, i) => {
    const r = Math.floor(i / cols);
    const c = i % cols;
    // A cascade from the top centre, where the fingers pull it from.
    const d = 0.2 + (r / Math.max(1, rows - 1)) * 0.45 + (Math.abs(c - (cols - 1) / 2) / ((cols - 1) / 2)) * 0.35;
    grid.append(rv(pluginItem(p, 'tile'), d * 0.8));
  });
  wrap.append(grid, rv(h('p', 'lg-foot launcher-mono', t('launcher.dismissHint', null, 'Swipe up with three fingers to close · Esc')), 1));
  return wrap;
}

function buildSheet(ctx) {
  const sheet = h('section', 'ls-sheet launcher-surface');
  const head = h('header', 'ls-head');
  const title = h('div', 'ls-title');
  title.append(
    rv(h('span', 'launcher-mono ls-eyebrow', t('launcher.installed', { count: plugins.length }, `Plugins · ${plugins.length} installed`)), 0),
    rv(h('h1', '', null), 0.04),
  );
  title.lastChild.append(h('span', '', t('launcher.sheetTitle', null, 'What shall we open?')));
  head.append(title, rv(searchField(t('launcher.search', null, 'Search')), 0.08), rv(manageButton(), 0.1));

  const main = h('div', 'ls-body');
  let k = 0;
  if (ctx.windows.length || ctx.recents.length) {
    const aside = h('aside', 'ls-aside');
    if (ctx.windows.length) {
      aside.append(rv(sectionHead(t('launcher.windows', null, 'Open windows'), ctx.windows.length), 0.04));
      ctx.windows.slice(0, 3).forEach((tile, i) => aside.append(rv(windowItem(tile, 232), 0.08 + i * 0.06)));
    }
    if (ctx.recents.length) {
      aside.append(rv(sectionHead(t('launcher.recents', null, 'Recent files')), 0.1));
      ctx.recents.forEach((entry, i) => aside.append(rv(recentItem(entry, 'row'), 0.14 + i * 0.05)));
    }
    main.append(aside);
  } else {
    sheet.classList.add('is-wide');
  }
  const cats = h('div', 'ls-cats');
  cats.append(resultsBlock());
  const groups = new Map();
  for (const p of plugins) {
    const cat = categoryOf(p);
    if (!groups.has(cat)) groups.set(cat, []);
    groups.get(cat).push(p);
  }
  for (const [cat, list] of groups) {
    const section = h('section', 'ls-cat');
    section.append(rv(sectionHead(cat, list.length), Math.min(1, 0.1 + k * 0.035)));
    const rows = h('div', 'ls-list');
    for (const p of list) {
      k += 1;
      rows.append(rv(pluginItem(p, 'row'), Math.min(1, 0.12 + k * 0.035)));
    }
    section.append(rows);
    cats.append(section);
  }
  main.append(cats);
  const grab = h('div', 'ls-grab launcher-mono');
  grab.append(h('i'), h('span', '', t('launcher.pullUp', null, 'Pull up to close')));
  sheet.append(head, main, grab);
  return sheet;
}

function buildCommand(ctx) {
  const pal = h('section', 'lc-pal launcher-surface');
  const input = rv(searchField(t('launcher.commandPlaceholder', null, 'Open a plugin or a file…')), 0.2);
  input.append(h('kbd', 'launcher-kbd launcher-mono', 'esc'));
  pal.append(input);
  if (ctx.windows.length) {
    const row = h('div', 'launcher-strip lc-windows');
    ctx.windows.slice(0, 4).forEach((tile, i) => row.append(rv(windowItem(tile, 132), 0.26 + i * 0.03)));
    pal.append(row);
  }
  const list = h('div', 'lc-list');
  let k = 0;
  const d = () => Math.min(1, 0.3 + (k++) * 0.04);
  if (ctx.recents.length) {
    list.append(rv(sectionHead(t('launcher.recents', null, 'Recent files')), d()));
    ctx.recents.forEach((entry) => list.append(rv(recentItem(entry, 'row'), d())));
  }
  list.append(rv(sectionHead(t('launcher.plugins', null, 'Plugins'), plugins.length), d()));
  plugins.forEach((p) => list.append(rv(pluginItem(p, 'row'), d())));
  list.append(resultsBlock());
  list.append(h('p', 'launcher-empty lc-empty hidden', t('launcher.noResults', null, 'Nothing matches.')));
  const foot = h('footer', 'lc-foot launcher-mono');
  foot.append(
    h('span', '', t('launcher.keysPick', null, '↑↓ choose')),
    h('span', '', t('launcher.keysOpen', null, '↵ open')),
    h('span', 'lc-sp'),
    h('span', '', t('launcher.count', { count: plugins.length }, `${plugins.length} plugins`)),
  );
  pal.append(list, rv(foot, 0.6));
  return pal;
}

function buildMosaic(ctx) {
  const wrap = h('div', 'lm-wrap');
  const head = h('header', 'lm-head');
  const date = new Date().toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'long' });
  head.append(
    h('h1', '', t('launcher.greeting', null, 'Welcome back.')),
    h('span', 'launcher-mono lm-date', date),
    searchField(t('launcher.search', null, 'Search')),
  );
  wrap.append(rv(head, 0), resultsBlock());
  const grid = h('div', 'lm-grid');
  if (ctx.windows.length) {
    grid.append(rv(h('div', 'launcher-section launcher-mono lm-label', t('launcher.windows', null, 'Open windows')), 0.06));
    const row = h('div', 'lm-windows');
    ctx.windows.slice(0, 4).forEach((tile, i) => row.append(rv(windowItem(tile, 280), 0.1 + i * 0.06)));
    grid.append(row);
  }
  if (ctx.recents.length) {
    grid.append(rv(h('div', 'launcher-section launcher-mono lm-label', t('launcher.recents', null, 'Recent files')), 0.14));
    const row = h('div', 'lm-recents');
    ctx.recents.forEach((entry, i) => {
      const tile = recentItem(entry, 'tile');
      // Each tile grows out of its own corner.
      tile.style.setProperty('--ox', `${(i / Math.max(1, ctx.recents.length - 1)) * 100}%`);
      row.append(rv(tile, 0.18 + i * 0.07));
    });
    grid.append(row);
  }
  const all = h('div', 'lm-all');
  const allHead = sectionHead(t('launcher.allPlugins', { count: plugins.length }, `All plugins · ${plugins.length}`));
  allHead.append(manageButton());
  const apps = h('div', 'lm-apps');
  plugins.forEach((p, i) => apps.append(rv(pluginItem(p, 'tile', 52), Math.min(1, 0.45 + i * 0.02))));
  all.append(allHead, apps);
  grid.append(rv(all, 0.4));
  wrap.append(grid);
  return wrap;
}

const BUILD = { grid: buildGrid, sheet: buildSheet, command: buildCommand, mosaic: buildMosaic };

function render() {
  if (!body) return;
  const prefs = getLauncher();
  const windows = prefs.windows ? openTiles() : [];
  const recentList = prefs.recents ? recents.slice(0, RECENT_COUNT[prefs.style]) : [];
  const sig = JSON.stringify([
    prefs, plugins.map((p) => [p.name, p.description, p.category]), [...active],
    recentList.map((r) => [r.path, r.modified]), windows.map((w) => w.dataset.plugin), !!filesModule,
  ]);
  if (sig === signature && body.childElementCount) return;
  signature = sig;
  const focusWasIn = body.contains(document.activeElement);
  body.textContent = '';
  panel.dataset.style = prefs.style;
  if (!plugins.length) {
    if (!loaded) return;
    body.append(h('p', 'launcher-empty', t('launcher.noPlugins', null, 'No plugins installed')));
    return;
  }
  body.append(BUILD[prefs.style]({ windows, recents: recentList }));
  renderResults();
  const input = body.querySelector('.launcher-search-input');
  if (typedEarly && input) {
    // Keys typed before the field existed: show them and search.
    typedEarly = false;
    input.focus();
    filter();
    scheduleSearch();
  } else if (focusWasIn) input?.focus();
}

/** Apply the query: non-matching items step back (the layout never jumps). */
function filter() {
  if (!body) return;
  const q = norm(query.trim());
  // The phone's home screen: typing shows one list of answers.
  const lp = body.querySelector('.lp-wrap');
  if (lp) {
    lp.classList.toggle('is-searching', !!q);
    lp.classList.toggle('no-apps', !!q && !plugins.some((p) => norm(`${p.name} ${label(p.name)} ${p.description || ''} ${p.category || ''}`).includes(q)));
  }
  const picks = body.querySelectorAll('.launcher-pick');
  let hits = 0;
  for (const item of picks) {
    if (item.classList.contains('launcher-result')) continue;
    const match = !q || (item.dataset.search || '').includes(q);
    item.classList.toggle('is-off', !match);
    if (match) hits += 1;
  }
  // Grid and mosaic search like the overview of a desktop: the matching
  // plugins first, then the settings and the rest found (css).
  const sheet = body.querySelector('.lg-wrap, .lm-wrap');
  if (sheet) {
    sheet.classList.toggle('is-searching', !!q);
    sheet.classList.toggle('no-apps', !!q && hits === 0);
  }
  // The palette lists only the matches, and hides a section left empty.
  if (panel.dataset.style === 'command') {
    for (const head of body.querySelectorAll('.lc-list > .launcher-section')) {
      let next = head.nextElementSibling;
      let any = false;
      while (next && !next.classList.contains('launcher-section')) {
        if (next.classList.contains('launcher-pick') && !next.classList.contains('is-off')) any = true;
        next = next.nextElementSibling;
      }
      head.classList.toggle('hidden', !any);
    }
    const none = !body.querySelector('.lc-list > .launcher-pick:not(.is-off), .lc-list .launcher-result');
    body.querySelector('.lc-empty')?.classList.toggle('hidden', !none);
  }
  const own = body.querySelectorAll('.launcher-pick:not(.launcher-result)').length;
  const more = body.querySelectorAll('.launcher-result').length;
  for (const count of body.querySelectorAll('.launcher-search-count')) {
    count.textContent = q ? `${hits + more} / ${own + more}` : '';
  }
  const sel = body.querySelector('.launcher-pick.is-sel');
  // The first match is marked, not scrolled to: it is at the top already,
  // and scrolling while the panel slides in would push the field away.
  if (!sel || sel.classList.contains('is-off')) select(q ? visiblePicks()[0] : null, { scroll: false });
}

/* ── Keyboard ────────────────────────────────────────────────── */

function visiblePicks() {
  return body ? [...body.querySelectorAll('.launcher-pick:not(.is-off)')] : [];
}

function select(item, { scroll = true } = {}) {
  for (const el of body?.querySelectorAll('.launcher-pick.is-sel') || []) el.classList.remove('is-sel');
  if (!item) return;
  item.classList.add('is-sel');
  if (scroll) item.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

/** Arrow navigation by geometry, so it works in every layout. */
function move(key) {
  const items = visiblePicks();
  if (!items.length) return;
  const current = body.querySelector('.launcher-pick.is-sel:not(.is-off)');
  const i = items.indexOf(current);
  if (i < 0) { select(items[0]); return; }
  if (key === 'ArrowRight' || key === 'ArrowLeft') {
    select(items[(i + (key === 'ArrowRight' ? 1 : -1) + items.length) % items.length]);
    return;
  }
  const down = key === 'ArrowDown';
  const r = current.getBoundingClientRect();
  const cx = r.left + r.width / 2;
  let best = null;
  let bestScore = Infinity;
  for (const item of items) {
    if (item === current) continue;
    const b = item.getBoundingClientRect();
    const dy = down ? b.top - (r.bottom - 4) : (r.top + 4) - b.bottom;
    if (dy < 0) continue;
    const score = dy + Math.abs(b.left + b.width / 2 - cx) * 0.7;
    if (score < bestScore) { bestScore = score; best = item; }
  }
  if (best) select(best);
}

/** The launcher is the phone's home screen (js/phoneShell.js): it stays up
 *  until a window takes the screen, so nothing but a pick dismisses it. */
function isHome() {
  return document.documentElement.dataset.launcherHome === '1';
}

function onKey(e) {
  if (!staged) return;
  if (e.key === 'Escape') {
    if (isHome()) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    closeLauncher();
    return;
  }
  // Typing anywhere searches: send the key to the field, also while the
  // panel is still sliding in, so the first letters are not lost.
  const input = body.querySelector('.launcher-search-input');
  const closing = document.documentElement.dataset.launcher === 'closing';
  if (!launching && !closing && document.activeElement !== input
      && e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
    // Type the key ourselves: a field focused during keydown does not
    // always receive that key's character, and on a first opening the
    // field may not exist yet (render() takes the query when it builds it).
    e.preventDefault();
    if (!input) {
      query += e.key;
      typedEarly = true;
      return;
    }
    input.focus();
    input.value += e.key;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    return;
  }
  if (!open || launching) return;
  if (['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'].includes(e.key)) {
    // Left/right move the caret while typing; up/down always pick.
    const typing = e.target?.classList?.contains('launcher-search-input') && query;
    if (typing && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) return;
    e.preventDefault();
    move(e.key);
    return;
  }
  if (e.key === 'Enter') {
    const item = body.querySelector('.launcher-pick.is-sel:not(.is-off)') || (query ? visiblePicks()[0] : null);
    if (!item) return;
    e.preventDefault();
    pick(item);
    return;
  }
}

/* ── Progress & lifecycle ────────────────────────────────────── */

export function isLauncherOpen() {
  return open;
}

/** True from `beginLauncher()` until the launcher is fully hidden again. */
export function isLauncherActive() {
  return staged;
}

function setPhase(phase) {
  const root = document.documentElement;
  if (phase) root.dataset.launcher = phase;
  else delete root.dataset.launcher;
}

/** Put the launcher on screen at progress 0 (or mark an open one closing). */
export function beginLauncher() {
  if (!panel) return false;
  if (staged) {
    setPhase(open ? 'closing' : 'opening');
    return true;
  }
  staged = true;
  launching = false;
  window.dispatchEvent(new CustomEvent('overlay:open', { detail: { which: 'launcher' } }));
  setLauncherProgress(0);
  setPhase('opening');
  // Picking happens here now: nothing behind may keep the keyboard.
  document.activeElement?.blur?.();
  panel.classList.remove('hidden', 'is-launching');
  // Set before the panel paints, so native pages hide as the panel appears.
  document.body.classList.add('launcher-active');
  render();
  void refresh();
  return true;
}

/** Render the launcher at `p` (0 = hidden, 1 = open). */
export function setLauncherProgress(p) {
  document.documentElement.style.setProperty('--launcher-p', clamp01(p).toFixed(4));
  // Beyond the ends (a rubber band) only the panel's travel stretches.
  const over = Number(p) > 1 ? Number(p) - 1 : Number(p) < 0 ? Number(p) : 0;
  document.documentElement.style.setProperty('--launcher-over', over.toFixed(4));
}

/** Settle: `true` leaves the launcher open, `false` hides it. */
export function endLauncher(openAtEnd) {
  if (!staged) return;
  const root = document.documentElement;
  if (openAtEnd) {
    open = true;
    setLauncherProgress(1);
    setPhase('open');
    return;
  }
  open = false;
  staged = false;
  launching = false;
  query = '';
  typedEarly = false;
  clearTimeout(searchTimer);
  searchSeq += 1;
  found = NOTHING;
  panel?.classList.add('hidden');
  panel?.classList.remove('is-launching');
  document.body.classList.remove('launcher-active');
  setPhase(null);
  root.style.removeProperty('--launcher-p');
  root.style.removeProperty('--launcher-over');
  // Drop the DOM (and any window copies) while hidden.
  if (body) body.textContent = '';
  signature = '';
  window.dispatchEvent(new Event('launcher:closed'));
}

/**
 * An interactive open (`wantOpen`) or close of the launcher, for a gesture to
 * drive or a discrete caller to `play()`. Null when there is nothing to do.
 */
export function launcherTransition(wantOpen) {
  running?.finishNow(true);
  if (wantOpen ? open : !staged) return null;
  if (!beginLauncher()) return null;
  setPhase(wantOpen ? 'opening' : 'closing');
  const transition = createTransition({
    apply: (k) => setLauncherProgress(wantOpen ? k : 1 - k),
    finish: (committed) => {
      if (running === transition) running = null;
      endLauncher(committed ? wantOpen : !wantOpen);
    },
  });
  running = transition;
  return transition;
}

export function openLauncher() {
  launcherTransition(true)?.play();
}

export function closeLauncher() {
  launcherTransition(false)?.play();
}

export function initLauncher() {
  if (panel) return;
  panel = document.getElementById('plugin-launcher');
  body = document.getElementById('plugin-launcher-body');
  if (!panel || !body) return;

  panel.addEventListener('click', (e) => {
    const item = e.target.closest('.launcher-pick');
    if (item && panel.contains(item)) {
      pick(item);
      return;
    }
    // A click on the frosted desktop (outside every surface) leaves.
    if (!isHome() && !e.target.closest('.launcher-surface, .launcher-search, .launcher-manage, .launcher-section, .launcher-strip, .lg-grid, .lm-grid, .lm-head')) {
      closeLauncher();
    }
  });

  window.addEventListener('keydown', onKey, true);

  window.addEventListener('overlay:open', (e) => {
    if (staged && e.detail?.which !== 'launcher') closeLauncher();
  });
  window.addEventListener('plugins:changed', () => {
    if (staged) void refresh(true);
  });
  window.addEventListener('launcher:change', () => {
    recentsAt = 0;
    if (staged) void refresh();
  });
  // A file saved anywhere is a new recent file.
  window.addEventListener('files:changed', () => { recentsAt = 0; });
  // An app's count changes: repaint its icons in place.
  window.addEventListener('plugin:badge', (e) => {
    const { name, count } = e.detail || {};
    if (!name) return;
    const n = Math.max(0, Number(count) || 0);
    if (n) badges.set(name, n); else badges.delete(name);
    document.querySelectorAll(`.launcher-plugin[data-plugin="${CSS.escape(name)}"]`).forEach(paintBadge);
  });
}
