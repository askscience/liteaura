import {
  searchBar, confirmDialog, promptDialog, slider as uiSlider, toolbar, toolButton,
  controlButton, icon, setIcon, iconButton, button, emptyState, toast, notify, modal, setTileGlow,
  setTileGlowFromUrl, glowGradient, listReveal, segmented, getActiveIconset,
} from '../../ui/index.js';
import {
  itemKind, aspectOf, matchesType, galleryOrder, groupByDate, layoutGroup, metrics, formatDuration,
} from './gallery.js';

/**
 * files.js — the Files plugin's window (GNOME Files / Nautilus style).
 *
 * Layout: the window bar (square back/forward buttons, a plain breadcrumb —
 * only the folder on screen while the bar is compact —, a type filter, a
 * search field, a grid/list switcher and the app menu — merged with the
 * window's title row by the tile manager), a Places rail that opens with the
 * names (a horizontal strip above the content in a narrow window or on a
 * phone), the gallery (subfolders on top, then the files per day: photos and
 * videos in justified rows, documents as pages; the maths in gallery.js) or
 * a column list, a Sushi-style Space quick-look and a status line along the
 * bottom edge (item count · selection). Lazy thumbnails (server JPEG/PNG,
 * PDF.js, video frame, text mini) and AI wiring (`file_*` outcomes) work as
 * before.
 *
 * Devices: removable drives (USB sticks, SD cards) are listed under the
 * places with an eject button. A mounted drive is browsed as `@volumes/<id>/…`
 * (src/volumes.rs); one that is not mounted yet mounts when picked. The
 * plugin's hud.js polls the list and shares it here (`files:volumes`). A
 * drive has no Trash, so deleting there is permanent and asked first.
 *
 * Bookmarks: folders the user pins (a folder's menu, the path menu or
 * Ctrl+D) are listed under the standard folders, stored server-side
 * (`/api/files/bookmarks`, src/bookmarks.rs) and follow a rename. A pinned
 * folder that is gone is muted; its row's close button unpins it.
 *
 * Archives (src/archive.rs): the menus compress the selection to .zip,
 * .tar.gz or .tar and extract a .zip / .tar / .tar.gz into a new folder
 * beside it. Quick-look on an archive browses its contents read-only, folder
 * by folder, with an Extract button.
 *
 * Touch: on a coarse pointer one tap opens an entry (a mouse keeps the
 * double-click), a long press opens the item menu (core contextMenu.js), and
 * "Select" — from the menus — enters a selection mode where taps toggle
 * entries, each wearing a check, until Done.
 */

import { openContextMenu } from '../../js/contextMenu.js';
import { copyText } from '../../js/clipboard.js';
import { pluginForFile, openWithPlugin, onOpenFromFiles, pickFiles } from '../../js/files.js';
import { apiFetch } from '../../js/api.js';
import { t, tp } from '../../js/i18n.js';

/** Something done, for a child's trophies (nothing on an adult's account or an older host). */
const familyEvent = (name, value) => { import('../../js/familyTrophies.js').then((m) => m.familyEvent(name, value)).catch(() => {}); };
import { openShareDialog, openSharesDialog } from './share.js';

export const FILES_PLUGIN = 'files';

/* ── state ──────────────────────────────────────────────────── */

let tileEl = null;
let shellEl = null;
let sidebarEl = null;
let placesEl = null;
let headerEl = null;
let pathbarEl = null;
let contentEl = null;
let statusEl = null;
let statusCountEl = null;
let statusSizeEl = null;
let searchWrap = null;
let searchInput = null;
let viewBtn = null;
let navBack = null;
let navFwd = null;
let menuBtn = null;
let doneBtn = null;
/** Selection mode: taps toggle entries instead of opening them. */
let selectMode = false;

let cwd = '';
let homeLabel = 'Home';
let allEntries = [];
let entries = [];
let selection = new Set();
let lastAnchor = null;
let view = localStorage.getItem('files.view') === 'list' ? 'list' : 'grid';
let showHidden = localStorage.getItem('files.hidden') === '1';
let sortKey = localStorage.getItem('files.sort') || 'name';
let sortDir = localStorage.getItem('files.sortDir') === 'desc' ? -1 : 1;
let history = [];
let forward = [];
let searchMode = false;
let query = '';
let mounted = false;
/** Removable drives (`GET /api/files/volumes`). */
let volumes = [];
let volumesInfo = { can_mount: false, automount: true };
/** Folders the user pinned to the sidebar (`GET /api/files/bookmarks`). */
let userBookmarks = [];
let shownCount = 0;      // entries on screen, for the status line
/** The bar's type filter: 'all' | 'photo' | 'video' | 'doc' (for this window). */
let typeFilter = 'all';
let filterEl = null;
let railToggle = null;
/** The places as a narrow column of icons (the default) or with their names. */
let railOpen = localStorage.getItem('files.places') === 'open';
/** The gallery on screen, kept to lay it out again when the window is resized. */
let gallery = null;
let resizeObserver = null;
let layoutFrame = 0;
let revealNext = false;  // the next render follows a folder load: reveal it

const textCache = new Map();   // rel -> Promise<string>
const renderCache = new Map(); // rel -> Promise<render data | null> (office)
const thumbCache = new Map();  // rel -> Promise<string|null> (dataURL)
let observer = null;

/** The virtual "Recent" place: the newest files of the classic folders
 *  (GET /api/files/recent), not a directory. The shell's launcher lists the
 *  same files, drawn with `renderFileThumb`. */
const RECENT = '@recent';
const isRecent = (p) => p === RECENT;
/** Where a new folder / upload lands: Recent is not a folder, so Home. */
const targetDir = () => (isRecent(cwd) ? '' : cwd);

const PLACES = [
  { labelKey: 'plugin.files.place.home', path: '', icon: 'ui/home' },
  { labelKey: 'plugin.files.place.recent', path: RECENT, icon: 'ui/history' },
  { labelKey: 'plugin.files.place.trash', path: '.Trash', icon: 'ui/trash' },
];
const BOOKMARKS = [
  { labelKey: 'plugin.files.place.desktop', path: 'Desktop', icon: 'ui/folder-desktop' },
  { labelKey: 'plugin.files.place.documents', path: 'Documents', icon: 'ui/folder-documents' },
  { labelKey: 'plugin.files.place.downloads', path: 'Downloads', icon: 'ui/folder-downloads' },
  { labelKey: 'plugin.files.place.music', path: 'Music', icon: 'ui/folder-music' },
  { labelKey: 'plugin.files.place.pictures', path: 'Pictures', icon: 'ui/folder-pictures' },
  { labelKey: 'plugin.files.place.public', path: 'Public', icon: 'ui/folder-public' },
  { labelKey: 'plugin.files.place.templates', path: 'Templates', icon: 'ui/folder-templates' },
  { labelKey: 'plugin.files.place.videos', path: 'Videos', icon: 'ui/folder-videos' },
];

/* Well-known folders wear their own coloured folder glyph (one per icon set);
   anything else uses the generic folder. */
const SPECIAL_FOLDERS = {
  desktop: 'ui/folder-desktop',
  documents: 'ui/folder-documents',
  downloads: 'ui/folder-downloads',
  music: 'ui/folder-music',
  pictures: 'ui/folder-pictures',
  public: 'ui/folder-public',
  templates: 'ui/folder-templates',
  videos: 'ui/folder-videos',
};
function folderIconFor(name) {
  return SPECIAL_FOLDERS[String(name || '').toLowerCase()] || 'ui/folder';
}
/* The monochrome base set draws every special folder as the same folder, so
   the places name theirs by their content instead (a column of icons must
   tell them apart without labels). A coloured set keeps its folders. */
const CONTENT_GLYPHS = {
  'ui/folder-desktop': 'ui/monitor',
  'ui/folder-documents': 'ui/doc',
  'ui/folder-downloads': 'ui/download',
  'ui/folder-music': 'ui/music',
  'ui/folder-pictures': 'ui/image',
  'ui/folder-public': 'ui/users',
  'ui/folder-templates': 'ui/file',
  'ui/folder-videos': 'ui/video',
};
function placeIcon(name) {
  return getActiveIconset() ? name : (CONTENT_GLYPHS[name] || name);
}

/* ── API ────────────────────────────────────────────────────── */

const enc = encodeURIComponent;
const rawUrl = (rel) => `/api/files/raw?path=${enc(rel)}`;
/** Drag payload type for a file dragged out of this window (see `web/js/files.js`). */
const SHINY_FILE_MIME = 'application/x-shiny-file';
const thumbUrl = (rel, size = 256) => `/api/files/thumb?path=${enc(rel)}&size=${size}`;
const videoInfoUrl = (rel) => `/api/files/video-info?path=${enc(rel)}`;
const videoFrameUrl = (rel, t = 1, size = 640) => `/api/files/video-frame?path=${enc(rel)}&t=${enc(t)}&size=${size}`;
const downloadUrl = (rel) => `/api/files/download?path=${enc(rel)}`;

async function apiList(path) {
  const res = await apiFetch(`/api/files/list?path=${enc(path)}`);
  return res?.data;
}
async function apiText(path) {
  if (textCache.has(path)) return textCache.get(path);
  const p = apiFetch(`/api/files/text?path=${enc(path)}`)
    .then((r) => r?.data?.content || '')
    .catch(() => '');
  textCache.set(path, p);
  return p;
}
async function apiRead(path) {
  const res = await apiFetch(`/api/files/read?path=${enc(path)}`);
  return res?.data?.content || '';
}
async function apiRender(path) {
  const res = await apiFetch(`/api/files/render?path=${enc(path)}`);
  return res?.data;
}
function apiRenderCached(path) {
  if (renderCache.has(path)) return renderCache.get(path);
  const p = apiRender(path).catch(() => null);
  renderCache.set(path, p);
  return p;
}
const apiMkdir = (path) => apiFetch('/api/files/mkdir', { method: 'POST', body: JSON.stringify({ path }) });
const apiDelete = (path) => apiFetch('/api/files/delete', { method: 'POST', body: JSON.stringify({ path }) });
const apiRename = (from, to) => apiFetch('/api/files/rename', { method: 'POST', body: JSON.stringify({ from, to }) });
const apiRestore = (name) => apiFetch('/api/files/restore', { method: 'POST', body: JSON.stringify({ name }) });
const apiEmptyTrash = () => apiFetch('/api/files/empty-trash', { method: 'POST' });
const apiVolumes = () => apiFetch('/api/files/volumes').then((r) => r?.data || null);
const apiVolume = (action, id) => apiFetch(`/api/files/volumes/${action}`, { method: 'POST', body: JSON.stringify({ id }) });
const apiAutomount = (enabled) => apiFetch('/api/files/volumes/automount', { method: 'POST', body: JSON.stringify({ enabled }) });
/** The newest files of the classic home folders, newest first. */
const postJson = (url, body) => apiFetch(url, { method: 'POST', body: JSON.stringify(body) });
const apiBookmarks = () => apiFetch('/api/files/bookmarks').then((r) => r?.data?.bookmarks || []);
const apiBookmarkAdd = (path, name = '') => postJson('/api/files/bookmarks', { path, name }).then((r) => r?.data?.bookmarks || []);
const apiBookmarkRemove = (path) => postJson('/api/files/bookmarks/remove', { path }).then((r) => r?.data?.bookmarks || []);
const apiArchive = (path) => apiFetch(`/api/files/archive?path=${enc(path)}`).then((r) => r?.data || null);
const apiExtract = (path) => postJson('/api/files/archive/extract', { path }).then((r) => r?.data || null);
const apiCompress = (paths, name, format) => postJson('/api/files/archive/compress', { paths, name, format }).then((r) => r?.data || null);

/** Archives the server can open (src/archive.rs). */
export function isArchiveName(name) {
  return /\.(zip|tar|tgz|tar\.gz)$/i.test(String(name || ''));
}

export async function apiRecent(limit = 40) {
  const res = await apiFetch(`/api/files/recent?limit=${limit}`);
  return res?.data?.entries || [];
}
async function apiSearch(q, path = '') {
  const res = await apiFetch(`/api/files/search?q=${enc(q)}&path=${enc(path)}`);
  return res?.data?.results || [];
}

/* ── helpers ────────────────────────────────────────────────── */

function isTrashPath(p) {
  return p === '.Trash' || (p || '').startsWith('.Trash/');
}
/** `@volumes/<id>/…`: a path on a removable drive. */
const VOLUMES = '@volumes';
function isVolumePath(p) {
  return (p || '').startsWith(`${VOLUMES}/`);
}
function volumeIdOf(p) {
  return isVolumePath(p) ? p.split('/')[1] || '' : '';
}
function volumeRoot(id) {
  return `${VOLUMES}/${id}`;
}
function parentOf(p) {
  const parts = (p || '').split('/').filter(Boolean);
  parts.pop();
  return parts.join('/');
}
function baseName(p) {
  const parts = (p || '').split('/').filter(Boolean);
  return parts.length ? parts[parts.length - 1] : homeLabel;
}
function joinPath(dir, name) {
  return dir ? `${dir}/${name}` : name;
}
function formatSize(n) {
  if (!n) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${v < 10 && i > 0 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}
function formatWhen(secs) {
  if (!secs) return '';
  const d = new Date(secs * 1000);
  const now = new Date();
  const day = 86_400_000;
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const ms = d.getTime();
  const time = d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  if (ms >= startOfToday) return t('plugin.files.when.today', { time }, `Today ${time}`);
  if (ms >= startOfToday - day) return t('plugin.files.when.yesterday', { time }, `Yesterday ${time}`);
  if (ms >= startOfToday - 6 * day) return d.toLocaleDateString([], { weekday: 'long' });
  return d.toLocaleDateString([], { month: 'short', day: 'numeric', year: 'numeric' });
}
function entryIcon(entry) {
  if (entry.kind === 'dir') return folderIconFor(entry.name);
  if (entry.kind === 'symlink') return 'ui/forward';
  if (entry.is_image) return 'ui/image';
  if (entry.is_pdf) return 'ui/doc';
  if (entry.is_video) return 'ui/video';
  if (entry.is_audio) return 'ui/music';
  if (entry.is_archive) return 'ui/archive';
  return 'ui/file';
}
function visibleEntries() {
  const list = entries.filter((e) => (showHidden || !e.hidden)
    && (e.kind === 'dir' || matchesType(e, typeFilter)));
  // The gallery groups by date: folders by name, then files newest first.
  if (view === 'grid') return galleryOrder(list);
  // Recent keeps the server's newest-first order.
  if (isRecent(cwd) && !searchMode) return list;
  return sortEntries(list);
}
function sortEntries(list) {
  const s = [...list];
  s.sort((a, b) => {
    if (a.kind === 'dir' && b.kind !== 'dir') return -1;
    if (a.kind !== 'dir' && b.kind === 'dir') return 1;
    let r = 0;
    if (sortKey === 'size') r = (a.size || 0) - (b.size || 0);
    else if (sortKey === 'modified') r = (a.modified || 0) - (b.modified || 0);
    else r = a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' });
    return r * sortDir;
  });
  return s;
}
function selectionEntries() {
  return allEntries.filter((e) => selection.has(e.path));
}
function updateStatus() {
  if (!statusEl) return;
  const sel = selectionEntries();
  const count = tp('plugin.files.status.items', shownCount, null, `${shownCount} items`);
  statusCountEl.textContent = sel.length
    ? t('plugin.files.status.countSelected', { count, selected: sel.length }, `${count} · ${sel.length} selected`)
    : count;
  // The right edge carries the selection's size — only when there is one to
  // report (folders have no size of their own).
  const bytes = sel.reduce((n, e) => n + (e.kind === 'file' ? (e.size || 0) : 0), 0);
  statusSizeEl.textContent = bytes ? formatSize(bytes) : '';
}
function cssEscape(s) {
  return String(s).replace(/["\\]/g, '\\$&');
}
function moveSelection(delta) {
  const list = visibleEntries();
  if (!list.length) return;
  const anchor = selection.size ? [...selection][selection.size - 1] : null;
  let idx = list.findIndex((x) => x.path === anchor);
  if (idx < 0) idx = delta > 0 ? -1 : list.length;
  const next = Math.max(0, Math.min(list.length - 1, idx + delta));
  selectEntry(list[next], {});
  const el = contentEl.querySelector(`.files-entry[data-path="${cssEscape(list[next].path)}"]`);
  el?.scrollIntoView({ block: 'nearest' });
}

/* ── thumbnails ─────────────────────────────────────────────── */

let slots = 0;
const waiters = [];
async function withSlot(fn) {
  if (slots >= 2) await new Promise((r) => waiters.push(r));
  slots++;
  try { return await fn(); } finally { slots--; waiters.shift()?.(); }
}
function makeImg(src) {
  const img = document.createElement('img');
  img.className = 'files-grid-img';
  img.alt = '';
  img.src = src;
  return img;
}
function thumbIcon(host, entry) {
  host.innerHTML = '';
  host.classList.remove('files-thumb--mini');
  host.classList.add('files-thumb--icon');
  // A gallery box asks for its glyph at the size of the box.
  const ic = icon(entryIcon(entry), { size: Number(host.dataset.glyph) || 24 });
  host.appendChild(ic);
}
/** Thumbnail size for the gallery: sharp on a dense screen, light otherwise
 *  (the two sizes the server caches, see fs_util::THUMB_SIZES). */
function galleryThumbSize() {
  return (window.devicePixelRatio || 1) >= 1.5 ? 512 : 320;
}
function imageThumb(host, entry, size = 320) {
  const img = document.createElement('img');
  img.className = 'files-grid-img';
  img.alt = '';
  img.decoding = 'async';
  img.loading = 'lazy';
  img.src = thumbUrl(entry.path, size);
  img.addEventListener('error', () => {
    if (img.dataset.fallback) { thumbIcon(host, entry); return; }
    img.dataset.fallback = '1';
    img.src = rawUrl(entry.path);
  });
  host.innerHTML = '';
  host.classList.remove('files-thumb--icon');
  host.appendChild(img);
}
async function cachedThumb(host, entry, producer) {
  if (thumbCache.has(entry.path)) {
    const url = await thumbCache.get(entry.path);
    if (!host.isConnected) return;
    url ? (host.innerHTML = '', host.appendChild(makeImg(url)), host.classList.remove('files-thumb--icon')) : thumbIcon(host, entry);
    return;
  }
  const p = withSlot(producer).catch(() => null);
  thumbCache.set(entry.path, p);
  const url = await p;
  if (!host.isConnected) return;
  if (url) { host.innerHTML = ''; host.classList.remove('files-thumb--icon'); host.appendChild(makeImg(url)); }
  else thumbIcon(host, entry);
}
/**
 * Video posters come from the server (ffmpeg), never from a `<video>` +
 * `<canvas>` here. The browser route depends on the host webview's media stack,
 * so the same file showed a frame in Chrome and nothing in the native shell.
 * ffmpeg decodes one still frame on every platform; the video itself is streamed
 * untouched from `/raw`.
 */
function videoThumb(host, entry, size = 320) {
  host.innerHTML = '';
  host.classList.remove('files-thumb--icon');
  const img = document.createElement('img');
  img.className = 'files-grid-img';
  img.alt = '';
  img.loading = 'lazy';
  img.decoding = 'async';
  img.src = thumbUrl(entry.path, size);
  img.addEventListener('error', () => { thumbIcon(host, entry); });
  host.appendChild(img);
  const badge = document.createElement('span');
  badge.className = 'files-thumb-play';
  void setIcon(badge, 'ui/play', { size: 16 });
  host.appendChild(badge);
}
async function textThumb(host, entry) {
  const text = await apiText(entry.path);
  if (!host.isConnected) return;
  host.innerHTML = '';
  host.classList.remove('files-thumb--icon');
  host.classList.add('files-thumb--mini');
  const pre = document.createElement('pre');
  pre.className = 'files-mini';
  pre.textContent = (text || '').split('\n').slice(0, 8).join('\n') || ' ';
  host.appendChild(pre);
}
/** Office files get a real content mini (rendered via /api/files/render), not
 *  an icon: a tiny typeset page, a small table, or the first slide. */
async function officeThumb(host, entry) {
  host.innerHTML = '';
  host.classList.remove('files-thumb--doc');
  host.classList.add('files-thumb--mini', 'files-thumb--office');
  const page = document.createElement('div');
  page.className = 'files-mini-page';
  host.appendChild(page);
  const data = await apiRenderCached(entry.path);
  if (!host.isConnected) return;
  if (!data) { officeBadge(host, entry); return; }
  try {
    renderOfficeMini(page, data);
    if (!page.childNodes.length) officeBadge(host, entry);
  } catch (_) {
    officeBadge(host, entry);
  }
}

/** Fallback when a document can't be rendered: an accent document badge. */
function officeBadge(host, entry) {
  host.innerHTML = '';
  host.classList.remove('files-thumb--mini', 'files-thumb--office');
  host.classList.add('files-thumb--doc');
  const which = entry.ext === 'ods' ? 'ui/calc' : entry.ext === 'odp' ? 'ui/present' : 'ui/doc';
  const badge = document.createElement('span');
  badge.className = 'files-doc-badge';
  badge.textContent = (entry.ext || '').toUpperCase();
  host.append(icon(which, { size: 24 }), badge);
}

function renderOfficeMini(page, data) {
  page.innerHTML = '';
  if (data.format === 'doc') {
    page.classList.add('is-doc');
    page.innerHTML = data.html || '';
    sanitizeDocHtml(page);
    return;
  }
  if (data.format === 'sheet') {
    const grid = (data.grid || []).slice(0, 5).map((r) => (r || []).slice(0, 5));
    const table = document.createElement('table');
    table.className = 'files-mini-sheet';
    grid.forEach((row, r) => {
      const tr = document.createElement('tr');
      for (const v of row) {
        const cell = document.createElement(r === 0 ? 'th' : 'td');
        cell.textContent = v == null ? '' : String(v);
        tr.appendChild(cell);
      }
      table.appendChild(tr);
    });
    page.appendChild(table);
    return;
  }
  if (data.format === 'slides') {
    const s = (data.slides || [])[0];
    if (!s) return;
    page.classList.add('is-slide');
    if (s.title) { const t = document.createElement('div'); t.className = 'files-mini-slide-title'; t.textContent = s.title; page.appendChild(t); }
    if (s.subtitle) { const t = document.createElement('div'); t.className = 'files-mini-slide-sub'; t.textContent = s.subtitle; page.appendChild(t); }
    for (const b of (s.bullets || []).slice(0, 4)) {
      const d = document.createElement('div'); d.className = 'files-mini-slide-bullet'; d.textContent = `• ${b}`; page.appendChild(d);
    }
    if (!s.title && !(s.bullets || []).length && s.body) {
      const d = document.createElement('div'); d.className = 'files-mini-slide-bullet'; d.textContent = s.body.slice(0, 160); page.appendChild(d);
    }
  }
}

/**
 * Draw a file's preview into `host` — the very thumbnails of the grid (server
 * PNG, PDF.js page, office mini, text mini, video poster, else the type
 * glyph). Exported for the shell's launcher, which shows recent files with
 * them; `host` gets the `.files-thumb` box (css/tiles.css).
 */
export function renderFileThumb(host, entry) {
  host.classList.add('files-thumb');
  hydrateThumb(host, entry);
}

function hydrateThumb(host, entry) {
  if (entry.kind === 'dir' || entry.kind === 'symlink') { thumbIcon(host, entry); return; }
  if (entry.is_image) { imageThumb(host, entry); return; }
  if (entry.is_video) { videoThumb(host, entry); return; }
  if (entry.is_pdf) { host.classList.add('files-thumb--page'); void cachedThumb(host, entry, () => renderPdfPage(entry.path, 1, 260).then((c) => (c ? c.toDataURL('image/jpeg', 0.72) : null))); return; }
  if (entry.is_office) { void officeThumb(host, entry); return; }
  if (entry.is_text) { void textThumb(host, entry); return; }
  thumbIcon(host, entry);
}

/* ── PDF.js ─────────────────────────────────────────────────── */

let pdfjsPromise = null;
function loadPdfJs() {
  if (!pdfjsPromise) {
    pdfjsPromise = import('../../vendor/pdfjs/pdf.min.mjs').then((mod) => {
      mod.GlobalWorkerOptions.workerSrc = '/vendor/pdfjs/pdf.worker.min.mjs';
      return mod;
    }).catch(() => null);
  }
  return pdfjsPromise;
}
async function openPdfDoc(rel) {
  const pdfjs = await loadPdfJs();
  if (!pdfjs) return null;
  return pdfjs.getDocument({
    url: rawUrl(rel),
    cMapUrl: '/vendor/pdfjs/cmaps/',
    cMapPacked: true,
    standardFontDataUrl: '/vendor/pdfjs/standard_fonts/',
  }).promise;
}
async function renderPdfPage(rel, pageNum, targetWidth) {
  const doc = await openPdfDoc(rel);
  if (!doc) return null;
  const page = await doc.getPage(pageNum);
  const base = page.getViewport({ scale: 1 });
  const scale = targetWidth ? targetWidth / base.width : 1;
  const viewport = page.getViewport({ scale });
  const canvas = document.createElement('canvas');
  canvas.width = Math.max(1, Math.ceil(viewport.width));
  canvas.height = Math.max(1, Math.ceil(viewport.height));
  await page.render({ canvasContext: canvas.getContext('2d'), viewport }).promise;
  return canvas;
}

/* ── sidebar ────────────────────────────────────────────────── */

function buildSidebar() {
  sidebarEl = document.createElement('aside');
  sidebarEl.className = 'files-sidebar';

  placesEl = document.createElement('nav');
  placesEl.className = 'files-places';
  renderPlaces();
  sidebarEl.appendChild(placesEl);

  // The places fold into a column of icons; the button at the foot shows
  // their names again (and folds them back).
  railToggle = iconBtn('ui/chevron-right', '', toggleRail);
  railToggle.classList.add('files-rail-toggle');
  sidebarEl.appendChild(railToggle);
  syncRail();
}

function syncRail() {
  if (!sidebarEl) return;
  sidebarEl.classList.toggle('is-rail', !railOpen);
  const label = railOpen
    ? t('plugin.files.places.hideNames', null, 'Hide the names of places')
    : t('plugin.files.places.showNames', null, 'Show the names of places');
  railToggle.title = label;
  railToggle.setAttribute('aria-label', label);
  void setIcon(railToggle.querySelector('.ui-icon') || railToggle, railOpen ? 'ui/chevron-left' : 'ui/chevron-right', { size: 16 });
}

function toggleRail() {
  railOpen = !railOpen;
  localStorage.setItem('files.places', railOpen ? 'open' : 'rail');
  syncRail();
}

function renderPlaces() {
  if (!placesEl) return;
  placesEl.innerHTML = '';
  const addPlace = (place) => {
    const active = place.path === '' ? cwd === '' : cwd === place.path || cwd.startsWith(`${place.path}/`);
    const el = controlButton();
    el.type = 'button';
    el.className = 'files-place' + (active ? ' is-active' : '');
    el.dataset.path = place.path;
    el.title = t(place.labelKey);
    const ic = document.createElement('span');
    ic.className = 'files-place-icon';
    void setIcon(ic, placeIcon(place.icon), { size: 18 });
    const label = document.createElement('span');
    label.className = 'files-place-label';
    label.textContent = t(place.labelKey);
    el.append(ic, label);
    el.addEventListener('click', () => navigate(place.path));
    placesEl.appendChild(el);
  };
  PLACES.forEach(addPlace);
  const sep = document.createElement('div');
  sep.className = 'files-place-sep';
  placesEl.appendChild(sep);
  BOOKMARKS.forEach(addPlace);
  if (userBookmarks.length) {
    const pinSep = document.createElement('div');
    pinSep.className = 'files-place-sep';
    placesEl.appendChild(pinSep);
    userBookmarks.forEach(addUserBookmark);
  }
  if (volumes.length) {
    const devSep = document.createElement('div');
    devSep.className = 'files-place-sep';
    placesEl.appendChild(devSep);
    volumes.forEach(addVolume);
  }
}

/** A drive in the places: picking it opens it (mounting it first); the
 *  eject button unmounts every filesystem of the drive and powers it off. */
function addVolume(vol) {
  const root = volumeRoot(vol.id);
  const active = cwd === root || cwd.startsWith(`${root}/`);
  const row = document.createElement('div');
  row.className = 'files-place files-place--volume' + (active ? ' is-active' : '') + (vol.mounted ? '' : ' is-unmounted');
  row.dataset.path = root;
  const open = controlButton();
  open.type = 'button';
  open.className = 'files-place-open';
  open.title = vol.drive ? `${vol.label} · ${vol.drive}` : vol.label;
  const ic = document.createElement('span');
  ic.className = 'files-place-icon';
  void setIcon(ic, 'ui/usb-drive', { size: 18 });
  const label = document.createElement('span');
  label.className = 'files-place-label';
  label.textContent = vol.label;
  open.append(ic, label);
  open.addEventListener('click', () => void openVolume(vol));
  row.appendChild(open);
  if (vol.mounted || vol.can_eject) {
    const eject = iconButton({
      icon: 'ui/eject',
      size: 'sm',
      label: t('plugin.files.volume.eject', { name: vol.label }, `Eject “${vol.label}”`),
      onClick: (e) => { e.stopPropagation(); void ejectVolume(vol); },
    });
    eject.classList.add('files-place-eject');
    eject.disabled = !volumesInfo.can_mount;
    row.appendChild(eject);
  }
  placesEl.appendChild(row);
}

/* ── bookmarks ──────────────────────────────────────────────── */

/** A pinned folder: the same row as a drive (open + a small end button,
 *  styled by the core's `.files-place--volume` rules), with close to unpin. */
function addUserBookmark(b) {
  const active = cwd === b.path || cwd.startsWith(`${b.path}/`);
  const row = document.createElement('div');
  row.className = 'files-place files-place--volume files-place--bookmark'
    + (active ? ' is-active' : '') + (b.exists === false ? ' is-unmounted' : '');
  row.dataset.path = b.path;
  const open = controlButton();
  open.type = 'button';
  open.className = 'files-place-open';
  open.title = b.path || homeLabel;
  const ic = document.createElement('span');
  ic.className = 'files-place-icon';
  void setIcon(ic, isVolumePath(b.path) ? 'ui/usb-drive' : placeIcon(folderIconFor(baseName(b.path))), { size: 18 });
  const label = document.createElement('span');
  label.className = 'files-place-label';
  label.textContent = b.name || baseName(b.path) || homeLabel;
  open.append(ic, label);
  open.addEventListener('click', () => {
    if (b.exists === false) {
      toast(t('plugin.files.bookmark.missing', null, 'This folder is no longer there'), { type: 'error' });
      return;
    }
    void navigate(b.path);
  });
  const unpin = iconButton({
    icon: 'ui/close',
    size: 'sm',
    label: t('plugin.files.bookmark.remove', null, 'Remove from sidebar'),
    onClick: (e) => { e.stopPropagation(); void toggleBookmark(b.path, false); },
  });
  unpin.classList.add('files-place-eject');
  row.append(open, unpin);
  row.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    e.stopPropagation();
    openContextMenu([
      { type: 'item', label: t('plugin.files.ctx.open', null, 'Open'), icon: 'ui/expand', disabled: b.exists === false, onClick: () => void navigate(b.path) },
      { type: 'item', label: t('plugin.files.bookmark.rename', null, 'Rename bookmark…'), icon: 'ui/pencil', onClick: () => void renameBookmark(b) },
      { type: 'separator' },
      { type: 'item', label: t('plugin.files.bookmark.remove', null, 'Remove from sidebar'), icon: 'ui/close', onClick: () => void toggleBookmark(b.path, false) },
    ], e.clientX, e.clientY);
  });
  placesEl.appendChild(row);
}

function isBookmarked(path) {
  return userBookmarks.some((b) => b.path === path);
}

/** Folders that can be pinned: not Recent, not inside the Trash. */
function canBookmark(path) {
  return typeof path === 'string' && !isRecent(path) && !isTrashPath(path);
}

async function loadBookmarks() {
  try {
    userBookmarks = await apiBookmarks();
  } catch (_) {
    userBookmarks = []; // an older server: no bookmarks
  }
  renderPlaces();
}

async function toggleBookmark(path, on = !isBookmarked(path)) {
  try {
    userBookmarks = on ? await apiBookmarkAdd(path) : await apiBookmarkRemove(path);
    renderPlaces();
    const name = baseName(path) || homeLabel;
    toast(on
      ? t('plugin.files.bookmark.added', { name }, `“${name}” added to the sidebar`)
      : t('plugin.files.bookmark.removed', { name }, `“${name}” removed from the sidebar`));
  } catch (e) {
    toast(e.message || t('plugin.files.bookmark.failed', null, 'Could not change the bookmark'), { type: 'error' });
  }
}

async function renameBookmark(b) {
  const name = await promptDialog(t('plugin.files.bookmark.renameTitle', null, 'Bookmark name'), b.name || baseName(b.path));
  if (!name || !name.trim()) return;
  try {
    userBookmarks = await apiBookmarkAdd(b.path, name.trim());
    renderPlaces();
  } catch (e) {
    toast(e.message || t('plugin.files.bookmark.failed', null, 'Could not change the bookmark'), { type: 'error' });
  }
}

/* ── archives ───────────────────────────────────────────────── */

const ARCHIVE_FORMATS = [
  { format: 'zip', label: '.zip' },
  { format: 'tar.gz', label: '.tar.gz' },
  { format: 'tar', label: '.tar' },
];

/** Pack entries into a new archive beside them; the name is asked first. */
async function compressEntries(list, format = 'zip') {
  if (!list.length) return;
  const suggested = list.length === 1 ? list[0].name : t('plugin.files.archive.defaultName', null, 'Archive');
  const name = await promptDialog(t('plugin.files.archive.nameTitle', null, 'Archive name'), suggested);
  if (!name || !name.trim()) return;
  const done = toast(t('plugin.files.archive.compressing', null, 'Compressing…'), { duration: 60000 });
  try {
    const out = await apiCompress(list.map((e) => e.path), name.trim(), format);
    done?.remove?.();
    await refresh();
    if (out?.path) {
      revealPath(out.path);
      toast(t('plugin.files.archive.created', { name: baseName(out.path) }, `Created “${baseName(out.path)}”`));
    }
  } catch (e) {
    done?.remove?.();
    toast(e.message || t('plugin.files.archive.compressFailed', null, 'Could not create the archive'), { type: 'error' });
  }
}

/** Extract an archive into a new folder beside it, then select that folder. */
async function extractEntry(entry) {
  const done = toast(t('plugin.files.archive.extracting', null, 'Extracting…'), { duration: 60000 });
  try {
    const out = await apiExtract(entry.path);
    done?.remove?.();
    closePreview();
    await refresh();
    if (out?.path) {
      revealPath(out.path);
      toast(t('plugin.files.archive.extracted', { name: baseName(out.path) }, `Extracted to “${baseName(out.path)}”`));
    }
  } catch (e) {
    done?.remove?.();
    toast(e.message || t('plugin.files.archive.extractFailed', null, 'Could not extract the archive'), { type: 'error' });
  }
}

/** Select an entry of the open folder by path (after a create). */
function revealPath(path) {
  const found = allEntries.find((en) => en.path === path);
  if (!found) return;
  selection.clear();
  selection.add(found.path);
  lastAnchor = found.path;
  syncSelectionDom();
  updateStatus();
  contentEl?.querySelector(`.files-entry[data-path="${cssEscape(found.path)}"]`)?.scrollIntoView({ block: 'nearest' });
}

/** The archive's entries directly inside `dir` (folders first). */
export function archiveChildren(entries, dir) {
  const prefix = dir ? `${dir}/` : '';
  return entries
    .filter((e) => e.path.startsWith(prefix) && e.path.length > prefix.length && !e.path.slice(prefix.length).includes('/'))
    .sort((a, b) => (a.dir === b.dir ? a.path.localeCompare(b.path) : a.dir ? -1 : 1));
}

/** Quick-look for an archive: its contents, browsable, read-only. */
async function renderArchiveInto(view, entry) {
  const box = document.createElement('div');
  box.className = 'files-archive';
  const bar = document.createElement('div');
  bar.className = 'files-archive-bar';
  const up = toolButton('ui/arrow-up', t('plugin.files.archive.up', null, 'Up one folder'), () => show(parentOf(dir)));
  const where = document.createElement('span');
  where.className = 'files-archive-path';
  const extract = toolButton('ui/archive', t('plugin.files.archive.extract', null, 'Extract here'), () => void extractEntry(entry));
  bar.append(up, where, extract);
  const list = document.createElement('div');
  list.className = 'files-archive-list';
  list.setAttribute('role', 'list');
  const summary = document.createElement('div');
  summary.className = 'files-archive-summary';
  box.append(bar, list, summary);
  view.appendChild(box);
  list.textContent = t('plugin.files.preview.loading', null, 'Loading…');

  let data;
  try {
    data = await apiArchive(entry.path);
  } catch (e) {
    list.textContent = t('plugin.files.preview.cannotPreview', { message: e.message }, `Cannot preview: ${e.message}`);
    return;
  }
  const all = data?.entries || [];
  let dir = '';
  summary.textContent = [
    tp('plugin.files.status.items', data?.total_entries || 0, null, `${data?.total_entries || 0} items`),
    t('plugin.files.archive.unpacked', { size: formatSize(data?.total_size || 0) }, `${formatSize(data?.total_size || 0)} unpacked`),
    data?.truncated ? t('plugin.files.archive.truncated', null, 'only the first entries are shown') : '',
  ].filter(Boolean).join(' · ');

  function show(next) {
    dir = next || '';
    up.disabled = !dir;
    where.textContent = dir ? `${entry.name} / ${dir.split('/').join(' / ')}` : entry.name;
    list.innerHTML = '';
    const children = archiveChildren(all, dir);
    if (!children.length) {
      list.appendChild(emptyState({ icon: 'ui/archive', title: t('plugin.files.archive.empty', null, 'Nothing in here') }));
      return;
    }
    for (const child of children) {
      const name = child.path.slice(dir ? dir.length + 1 : 0);
      const row = child.dir ? controlButton() : document.createElement('div');
      if (child.dir) row.type = 'button';
      row.className = 'files-archive-row' + (child.dir ? ' is-dir' : '');
      row.setAttribute('role', 'listitem');
      const ic = document.createElement('span');
      ic.className = 'files-archive-icon';
      void setIcon(ic, child.dir ? 'ui/folder' : entryIcon({ kind: 'file', name, ext: (name.split('.').pop() || '').toLowerCase() }), { size: 16 });
      const label = document.createElement('span');
      label.className = 'files-archive-name';
      label.textContent = name;
      const size = document.createElement('span');
      size.className = 'files-archive-size';
      size.textContent = child.dir ? '' : formatSize(child.size);
      row.append(ic, label, size);
      if (child.dir) row.addEventListener('click', () => show(child.path));
      list.appendChild(row);
    }
  }
  show('');
}

async function openVolume(vol) {
  if (!vol.mounted) {
    if (!volumesInfo.can_mount) {
      toast(t('plugin.files.volume.noUdisks', null, 'Mounting drives needs udisks2 on this machine'), { type: 'error' });
      return;
    }
    try {
      await apiVolume('mount', vol.id);
    } catch (e) {
      toast(e.message || t('plugin.files.volume.mountFailed', null, 'Could not open the drive'), { type: 'error' });
      return;
    }
    await refreshVolumes();
  }
  await navigate(volumeRoot(vol.id));
}

async function ejectVolume(vol) {
  const onIt = isVolumePath(cwd) && volumeIdOf(cwd) === vol.id;
  if (onIt) await navigate('');
  try {
    await apiVolume('eject', vol.id);
    toast(t('plugin.files.volume.ejected', { name: vol.label }, `“${vol.label}” can be removed`));
  } catch (e) {
    toast(e.message || t('plugin.files.volume.ejectFailed', null, 'Could not eject the drive'), { type: 'error' });
  }
  await refreshVolumes();
}

/** Take a new drive list (from hud.js's poll or our own fetch). */
function applyVolumes(data) {
  if (!data) return;
  const before = JSON.stringify(volumes);
  volumes = Array.isArray(data.volumes) ? data.volumes : [];
  volumesInfo = { can_mount: !!data.can_mount, automount: data.automount !== false };
  if (!mounted || JSON.stringify(volumes) === before) return;
  // The drive on screen went away (pulled out, ejected elsewhere): go home.
  const id = volumeIdOf(cwd);
  if (id && !volumes.some((v) => v.id === id && v.mounted)) {
    void navigate('', { push: false });
    return;
  }
  renderPlaces();
  if (isVolumePath(cwd)) renderHeader();
}

async function refreshVolumes() {
  try { applyVolumes(await apiVolumes()); } catch (_) { /* no drives then */ }
}

async function toggleAutomount() {
  const next = !volumesInfo.automount;
  try {
    await apiAutomount(next);
    volumesInfo.automount = next;
  } catch (e) {
    toast(e.message || t('plugin.files.toast.settingFailed', null, 'Could not change the setting'), { type: 'error' });
  }
}

/* ── header ─────────────────────────────────────────────────── */

function iconBtn(iconName, label, onClick) {
  const btn = toolButton(iconName, label, onClick, { className: 'files-icon-btn' });
  return btn;
}

/** A coarse (touch) pointer: one tap opens, a long press is the menu. */
function coarsePointer() {
  return !!window.matchMedia?.('(pointer: coarse)')?.matches;
}

/**
 * The window bar: the tile manager merges it with the title row and folds it
 * in a narrow window (`compactToolbar`). Back, Forward, Menu and Done are
 * pinned; the view switch steps into the Menu while the bar is compact
 * (tiles.css), so the folding never has to.
 */
function buildHeader() {
  headerEl = document.createElement('div');
  headerEl.className = 'files-header';
  headerEl.dataset.windowBar = '';
  headerEl.setAttribute('role', 'toolbar');
  headerEl.setAttribute('aria-label', t('plugin.files.toolbar.label', null, 'Files toolbar'));

  navBack = iconBtn('ui/arrow-left', t('plugin.files.toolbar.back', null, 'Back'), goBack);
  navFwd = iconBtn('ui/arrow-left', t('plugin.files.toolbar.forward', null, 'Forward'), goForward);
  navFwd.classList.add('files-icon-btn--forward');
  navBack.dataset.keep = '';
  navFwd.dataset.keep = '';

  pathbarEl = document.createElement('nav');
  pathbarEl.className = 'files-pathbar';

  searchWrap = searchBar({
    placeholder: t('plugin.files.search.placeholder', null, 'Search files'),
    label: t('plugin.files.toolbar.search', null, 'Search'),
  });
  searchWrap.classList.add('files-search');
  searchInput = searchWrap.input;
  searchInput.addEventListener('input', () => {
    window.clearTimeout(searchInput.__t);
    searchInput.__t = window.setTimeout(() => void runSearch(searchInput.value), 250);
  });
  searchInput.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') { e.preventDefault(); exitSearch(); searchInput.blur(); }
  });

  // What the folder shows: everything, its photos, its videos or its
  // documents (folders stay, to keep the way around).
  filterEl = segmented({
    label: t('plugin.files.filter.label', null, 'Show'),
    value: typeFilter,
    options: [
      { value: 'all', label: t('plugin.files.filter.all', null, 'All'), icon: 'ui/grid' },
      { value: 'photo', label: t('plugin.files.filter.photo', null, 'Photos'), icon: 'ui/image' },
      { value: 'video', label: t('plugin.files.filter.video', null, 'Videos'), icon: 'ui/video' },
      { value: 'doc', label: t('plugin.files.filter.doc', null, 'Documents'), icon: 'ui/doc' },
    ],
    onChange: (next) => { typeFilter = next; selection.clear(); render(); },
  });
  filterEl.classList.add('files-filter');
  filterEl.dataset.keep = '';

  const actions = document.createElement('div');
  actions.className = 'files-header-actions';

  viewBtn = iconBtn(view === 'grid' ? 'ui/grid' : 'ui/list', t('plugin.files.toolbar.toggleView', null, 'Toggle view'), toggleView);
  const viewChevron = iconBtn('ui/chevron-down', t('plugin.files.toolbar.viewOptions', null, 'View options'), (e) => openViewMenu(e.currentTarget));
  viewChevron.classList.add('files-view-chevron');
  const split = document.createElement('div');
  split.className = 'files-view-split';
  split.append(viewBtn, viewChevron);
  actions.append(split);

  doneBtn = iconBtn('ui/check', t('plugin.files.toolbar.done', null, 'Done'), () => setSelectMode(false));
  doneBtn.classList.add('files-done-btn');
  doneBtn.dataset.keep = '';
  doneBtn.hidden = true;
  menuBtn = iconBtn('ui/more', t('plugin.files.toolbar.menu', null, 'Menu'), (e) => openAppMenu(e.currentTarget));
  menuBtn.classList.add('files-menu-btn');
  menuBtn.dataset.keep = '';
  menuBtn.setAttribute('aria-haspopup', 'menu');

  headerEl.append(navBack, navFwd, pathbarEl, filterEl, searchWrap, actions, doneBtn, menuBtn);
}

/** A crumb: muted and clickable for an ancestor; the folder on screen opens
 *  the path menu (its parents, when a narrow header hides them, and the
 *  folder's actions). `plain` keeps it text (Recent). */
function crumb(label, target, plain = false) {
  const current = target == null;
  const el = plain ? document.createElement('span') : controlButton();
  el.className = 'files-path-crumb' + (current ? ' is-current' : '');
  el.textContent = label;
  if (plain) return el;
  el.type = 'button';
  if (current) {
    el.setAttribute('aria-haspopup', 'menu');
    el.addEventListener('click', (e) => openPathMenu(e.currentTarget));
  } else {
    el.addEventListener('click', () => navigate(target));
  }
  return el;
}

function renderHeader() {
  if (!pathbarEl) return;
  navBack.disabled = history.length === 0;
  navFwd.disabled = forward.length === 0;
  navBack.classList.toggle('is-disabled', history.length === 0);
  navFwd.classList.toggle('is-disabled', forward.length === 0);
  // The glyph inside the button, not the button: painted onto the button the
  // icon would take the button's whole box (44px under a finger).
  void setIcon(viewBtn.querySelector('.ui-icon') || viewBtn, view === 'grid' ? 'ui/grid' : 'ui/list', { size: 16 });

  pathbarEl.innerHTML = '';
  if (isRecent(cwd)) {
    pathbarEl.appendChild(crumb(t('plugin.files.place.recent', null, 'Recent'), null, true));
    return;
  }
  let segs = cwd.split('/').filter(Boolean);
  let acc = '';
  if (isVolumePath(cwd)) {
    // A drive's root crumb is its name; the segments follow from there.
    const id = segs[1] || '';
    acc = volumeRoot(id);
    segs = segs.slice(2);
    const vol = volumes.find((v) => v.id === id);
    pathbarEl.appendChild(crumb(vol?.label || id, segs.length ? acc : null));
  } else {
    pathbarEl.appendChild(crumb(homeLabel, segs.length ? '' : null));
  }
  segs.forEach((seg, i) => {
    acc = acc ? `${acc}/${seg}` : seg;
    const sep = document.createElement('span');
    sep.className = 'files-path-sep';
    sep.textContent = '/';
    pathbarEl.append(sep, crumb(seg, i === segs.length - 1 ? null : acc));
  });

  const menu = iconBtn('ui/chevron-down', t('plugin.files.toolbar.pathActions', null, 'Path actions'), (e) => openPathMenu(e.currentTarget));
  menu.classList.add('files-path-menu');
  pathbarEl.appendChild(menu);
}

/* ── content ────────────────────────────────────────────────── */

function render() {
  if (!contentEl || !mounted) return;
  contentEl.innerHTML = '';
  contentEl.classList.toggle('is-gallery', view === 'grid');
  observer?.disconnect();
  observer = null;
  gallery = null;

  const list = visibleEntries();
  shownCount = list.length;
  updateStatus();
  const reveal = revealNext;
  revealNext = false;
  if (!list.length) {
    contentEl.appendChild(emptyState({
      icon: query ? 'ui/search' : 'ui/folder-open',
      title: query
        ? t('plugin.files.empty.noResults', null, 'No results found')
        : (isTrashPath(cwd)
          ? t('plugin.files.empty.trash', null, 'Trash is empty')
          : isRecent(cwd)
            ? t('plugin.files.empty.recent', null, 'No recent files')
            : typeFilter !== 'all' && entries.length
              ? t('plugin.files.empty.filter', null, 'Nothing of this kind here')
              : t('plugin.files.empty.folder', null, 'Folder is empty')),
      body: query
        ? t('plugin.files.empty.noMatch', { query }, `No files match “${query}”.`)
        : isRecent(cwd)
          ? t('plugin.files.empty.recentHint', null, 'Files you save in your home folders show up here.')
          : t('plugin.files.empty.dropHint', null, 'Drag files here or use the menu to upload.'),
    }));
    return;
  }

  observer = new IntersectionObserver((obs) => {
    for (const o of obs) {
      if (!o.isIntersecting) continue;
      observer.unobserve(o.target);
      if (o.target.__hydrate) { o.target.__hydrate(); continue; }
      const entry = o.target.__entry;
      const host = o.target.querySelector('.files-thumb');
      if (entry && host) hydrateThumb(host, entry);
    }
  }, { root: contentEl, rootMargin: '320px' });

  if (view === 'grid') {
    renderGallery(list);
  } else {
    contentEl.appendChild(columnHeader());
    const rows = document.createElement('div');
    rows.className = 'files-rows';
    for (const entry of list) rows.appendChild(rowEntry(entry));
    contentEl.appendChild(rows);
  }
  syncSelectionDom();
  // A folder that just loaded arrives in the user's motion language; re-renders
  // for a selection, a sort or a view switch stay put.
  if (reveal) void listReveal(contentEl.querySelectorAll('.files-entry'));
}

function columnHeader() {
  const head = document.createElement('div');
  head.className = 'files-col-head';
  const mk = (key, label, cls) => {
    const b = controlButton();
    b.type = 'button';
    b.className = `files-col ${cls}`;
    const span = document.createElement('span');
    span.textContent = label;
    b.appendChild(span);
    if (sortKey === key) {
      b.classList.add('is-sorted');
      const caret = document.createElement('span');
      caret.className = 'files-col-caret';
      void setIcon(caret, sortDir > 0 ? 'ui/chevron-up' : 'ui/chevron-down', { size: 11 });
      b.appendChild(caret);
    }
    b.addEventListener('click', () => {
      if (sortKey === key) sortDir = -sortDir;
      else { sortKey = key; sortDir = 1; }
      localStorage.setItem('files.sort', sortKey);
      localStorage.setItem('files.sortDir', sortDir < 0 ? 'desc' : 'asc');
      render();
    });
    return b;
  };
  head.append(
    mk('name', t('plugin.files.column.name', null, 'Name'), 'files-col-name'),
    mk('size', t('plugin.files.column.size', null, 'Size'), 'files-col-size'),
    mk('modified', t('plugin.files.column.modified', null, 'Modified'), 'files-col-when'),
  );
  return head;
}

function baseEntry(entry, cls) {
  const el = document.createElement('div');
  el.className = `files-entry ${cls}`;
  el.dataset.path = entry.path;
  el.tabIndex = -1;
  el.__entry = entry;
  el.title = entry.name;

  el.addEventListener('click', (e) => {
    e.stopPropagation();
    if (selectMode) { toggleSelected(entry); return; }
    selectEntry(entry, e);
    // A finger has no double-click: one tap opens, as on every phone. A
    // modifier keeps the click a plain selection (a keyboard beside a touch
    // screen); a long press became the menu and never reaches here.
    if (coarsePointer() && !e.ctrlKey && !e.metaKey && !e.shiftKey) openEntry(entry);
  });
  el.addEventListener('dblclick', () => { if (!selectMode) openEntry(entry); });
  // The check worn while selecting (tiles.css shows it in selection mode).
  const check = document.createElement('span');
  check.className = 'files-check';
  check.setAttribute('aria-hidden', 'true');
  void setIcon(check, 'ui/check', { size: 12 });
  el.appendChild(check);
  // A touch drag is the platform's long press: it must stay the menu.
  if (entry.kind !== 'dir' && !coarsePointer()) {
    // Drag a file into another window (e.g. a picture into Word). The payload
    // is the home-relative path; the target fetches the bytes itself.
    el.draggable = true;
    el.addEventListener('dragstart', (e) => {
      if (!e.dataTransfer) return;
      e.dataTransfer.effectAllowed = 'copy';
      e.dataTransfer.setData(SHINY_FILE_MIME, JSON.stringify({ path: entry.path, name: entry.name }));
      e.dataTransfer.setData('text/plain', entry.name);
    });
  }
  el.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') { e.preventDefault(); openEntry(entry); }
    if (e.key === ' ') { e.preventDefault(); void openPreview(entry); }
  });
  return el;
}

/** The small line under a name: "24 items" for a folder, "PDF · 2.4 MB" for a file. */
function entryMeta(entry) {
  if (entry.kind === 'dir') {
    return entry.count != null
      ? tp('plugin.files.status.items', entry.count, null, `${entry.count} items`)
      : t('plugin.files.status.folder', null, 'Folder');
  }
  const dot = entry.name.lastIndexOf('.');
  const ext = entry.ext || (dot > 0 ? entry.name.slice(dot + 1) : '');
  const size = formatSize(entry.size);
  return ext ? `${ext} · ${size}` : size;
}

/* ── gallery ────────────────────────────────────────────────── */

/**
 * The folder as a gallery: its subfolders as a row of big glyphs, then its
 * files grouped by when they changed (gallery.js), newest first. Pictures
 * fill justified rows; a group made mostly of documents names every item.
 * Items are built once; a resize only lays them out again (layoutGallery),
 * so no picture reloads.
 */
function renderGallery(list) {
  const root = document.createElement('div');
  root.className = 'files-gallery';
  const dirs = list.filter((e) => e.kind === 'dir');
  const files = list.filter((e) => e.kind !== 'dir');
  if (dirs.length) {
    const strip = document.createElement('div');
    strip.className = 'files-gallery-folders';
    for (const entry of dirs) strip.appendChild(galleryItem(entry, true));
    root.appendChild(strip);
  }
  const groups = groupByDate(files).map((group) => {
    const head = document.createElement('div');
    head.className = 'files-gallery-day';
    head.textContent = whenLabel(group.when);
    const body = document.createElement('div');
    body.className = 'files-gallery-group';
    root.append(head, body);
    const els = new Map(group.items.map((entry) => [entry.path, galleryItem(entry, false)]));
    // In the DOM at once, in order: the layout below only sizes and rows them,
    // and a window that is not on screen yet still has its entries.
    for (const el of els.values()) body.appendChild(el);
    return { items: group.items, els, body };
  });
  contentEl.appendChild(root);
  gallery = { groups, folders: root.querySelector('.files-gallery-folders'), width: 0 };
  layoutGallery();
}

/** A group's heading: Today, Yesterday, This week, a day or a month. */
function whenLabel(when) {
  switch (when.type) {
    case 'today': return t('plugin.files.group.today', null, 'Today');
    case 'yesterday': return t('plugin.files.group.yesterday', null, 'Yesterday');
    case 'week': return t('plugin.files.group.week', null, 'This week');
    case 'undated': return t('plugin.files.group.undated', null, 'No date');
    case 'month':
      return new Date(when.ms).toLocaleDateString([], { month: 'long', year: 'numeric' });
    default: {
      const d = new Date(when.ms);
      const year = d.getFullYear() === new Date().getFullYear() ? undefined : 'numeric';
      return d.toLocaleDateString([], { weekday: 'long', day: 'numeric', month: 'long', year });
    }
  }
}

/** One gallery item: the box (picture, page or glyph) and the name under it.
 *  `folder` builds a subfolder of the top row. */
function galleryItem(entry, folder) {
  const kind = folder ? 'glyph' : itemKind(entry);
  const el = baseEntry(entry, `files-entry--gallery is-${kind}${folder ? ' is-folder' : ''}${entry.is_video ? ' is-video' : ''}`);
  const box = document.createElement('div');
  box.className = 'files-gallery-box';
  const thumb = document.createElement('div');
  thumb.className = 'files-thumb files-gallery-thumb' + (kind === 'page' ? ' files-gallery-sheet' : '');
  box.appendChild(thumb);
  if (kind === 'media' && !coarsePointer()) {
    // A picture has no caption: its name rides its bottom edge under the pointer.
    const cap = document.createElement('span');
    cap.className = 'files-gallery-cap';
    cap.textContent = entry.name;
    box.appendChild(cap);
  }
  const name = document.createElement('div');
  name.className = 'files-gallery-name';
  const text = document.createElement('span');
  // Let a long name with underscores break at them rather than mid-word.
  text.textContent = entry.name.replace(/_/g, '_​');
  name.appendChild(text);
  el.append(box, name);
  el.__box = box;
  el.__thumb = thumb;
  el.__kind = kind;
  if (folder) {
    thumb.classList.add('files-thumb--folder');
    el.__hydrate = () => thumbIcon(thumb, entry);
  } else {
    el.__hydrate = () => hydrateGallery(el, entry);
  }
  observer.observe(el);
  return el;
}

function hydrateGallery(el, entry) {
  const host = el.__thumb;
  if (entry.is_image) { imageThumb(host, entry, galleryThumbSize()); return; }
  if (entry.is_video) {
    videoThumb(host, entry, galleryThumbSize());
    void videoDuration(entry).then((secs) => {
      if (!secs || !host.isConnected) return;
      const dur = document.createElement('span');
      dur.className = 'files-gallery-dur';
      dur.textContent = formatDuration(secs);
      host.appendChild(dur);
    });
    return;
  }
  hydrateThumb(host, entry);
}

const durations = new Map(); // path:mtime -> Promise<seconds|0>
function videoDuration(entry) {
  const key = `${entry.path}:${entry.modified}`;
  if (!durations.has(key)) {
    durations.set(key, withSlot(() => apiFetch(videoInfoUrl(entry.path)))
      .then((r) => (r?.ok === false ? 0 : Number((r?.data ?? r)?.duration) || 0))
      .catch(() => 0));
  }
  return durations.get(key);
}

/** The width the gallery lays out in: the content box less its padding. */
function galleryWidth() {
  const style = window.getComputedStyle?.(contentEl);
  const pad = style ? (parseFloat(style.paddingLeft) || 0) + (parseFloat(style.paddingRight) || 0) : 0;
  return Math.floor((contentEl.clientWidth || 0) - pad);
}

/** Lay the gallery out for the content's width (again after a resize). */
function layoutGallery() {
  layoutFrame = 0;
  if (!gallery || !contentEl?.isConnected) return;
  const width = galleryWidth();
  // Not on screen yet (a hidden window): the resize observer comes back.
  if (width < 80 || width === gallery.width) return;
  gallery.width = width;
  const m = metrics(width);
  const narrow = width < 560;
  contentEl.classList.toggle('is-narrow', narrow);
  const glyph = Math.round(m.caption * 0.42);
  if (gallery.folders) {
    const size = narrow ? 52 : 64;
    for (const el of gallery.folders.children) {
      el.__box.style.height = `${size + 8}px`;
      el.__thumb.dataset.glyph = String(size);
      const ic = el.__thumb.querySelector('.ui-icon');
      if (ic) { ic.style.width = `${size}px`; ic.style.height = `${size}px`; }
    }
  }
  for (const group of gallery.groups) {
    const { captions, rows, trailing = [] } = layoutGroup(group.items, width, m);
    const lines = [];
    const addRows = (list, captioned) => {
      for (const row of list) {
        const line = document.createElement('div');
        line.className = 'files-gallery-row' + (captioned ? ' has-captions' : '');
        line.style.gap = `${captioned ? m.captionGap : m.mediaGap}px`;
        for (const it of row.items) {
          const el = group.els.get(it.entry.path);
          sizeGalleryItem(el, it, captioned, glyph);
          line.appendChild(el);
        }
        lines.push(line);
      }
    };
    addRows(rows, captions);
    addRows(trailing, true);
    group.body.textContent = '';
    group.body.append(...lines);
  }
}

function scheduleGalleryLayout() {
  if (layoutFrame || !gallery) return;
  layoutFrame = requestAnimationFrame(layoutGallery);
}

/** Size one item: a picture fills its slot in a justified row; in a captioned
 *  row it keeps its shape at the row's height, a page is a sheet of paper and
 *  a glyph is drawn at the size of the box. */
function sizeGalleryItem(el, it, captioned, glyph) {
  el.style.width = `${it.width}px`;
  el.classList.toggle('has-caption', captioned);
  const box = el.__box;
  box.style.height = `${it.height}px`;
  const kind = el.__kind;
  const thumb = el.__thumb;
  if (kind === 'media') {
    box.style.width = captioned ? `${Math.min(it.width, Math.round(aspectOf(it.entry) * it.height))}px` : '';
  } else if (kind === 'page') {
    box.style.width = '';
    const room = Math.max(1, it.height - 8);
    const ar = aspectOf(it.entry);
    const w = Math.min(it.width - 8, Math.round(room * ar));
    thumb.style.width = `${w}px`;
    thumb.style.height = `${Math.round(w / ar)}px`;
  } else {
    box.style.width = '';
    thumb.dataset.glyph = String(glyph);
    const ic = thumb.querySelector('.ui-icon');
    if (ic) { ic.style.width = `${glyph}px`; ic.style.height = `${glyph}px`; }
  }
}

function rowEntry(entry) {
  const el = baseEntry(entry, 'files-entry--row');
  // The glyph sits in a small box (setIcon sizes the node it fills, so the
  // box is its parent).
  const ic = document.createElement('span');
  ic.className = 'files-row-icon';
  const glyph = document.createElement('span');
  void setIcon(glyph, entryIcon(entry), { size: 16 });
  ic.appendChild(glyph);
  if (entry.kind === 'dir') ic.classList.add('is-folder');
  const name = document.createElement('div');
  name.className = 'files-row-name';
  name.textContent = entry.name;
  const size = document.createElement('div');
  size.className = 'files-row-size';
  size.textContent = entry.kind === 'dir'
    ? (entry.count != null ? tp('plugin.files.status.items', entry.count, null, `${entry.count} items`) : '—')
    : formatSize(entry.size);
  const when = document.createElement('div');
  when.className = 'files-row-when';
  when.textContent = formatWhen(entry.modified);
  el.append(ic, name, size, when);
  return el;
}

function syncSelectionDom() {
  if (!contentEl) return;
  for (const el of contentEl.querySelectorAll('.files-entry')) {
    el.classList.toggle('is-selected', selection.has(el.dataset.path));
  }
}

/* ── navigation ─────────────────────────────────────────────── */

async function navigate(rel, { push = true, clearForward = true } = {}) {
  if (searchMode || searchInput?.value) exitSearch(true);
  if (push && rel !== cwd) {
    history.push(cwd);
    if (clearForward) forward = [];
  }
  cwd = rel;
  selection.clear();
  await load();
}

async function load() {
  revealNext = true;
  try {
    const data = isRecent(cwd) ? { entries: await apiRecent() } : await apiList(cwd);
    if (!mounted) return;
    homeLabel = t('plugin.files.place.home', null, 'Home');
    allEntries = data?.entries || [];
    entries = allEntries;
    updateGlow();
  } catch (e) {
    if (!mounted) return;
    allEntries = []; entries = [];
    toast(e.message || t('plugin.files.toast.openFailed', null, 'Could not open folder'), { type: 'error' });
  }
  renderPlaces();
  renderHeader();
  render();
}

async function refresh() {
  textCache.clear();
  renderCache.clear();
  await load();
}
function goUp() {
  if (!cwd) return;
  if (isVolumePath(cwd) && cwd === volumeRoot(volumeIdOf(cwd))) return;
  void navigate(parentOf(cwd));
}
function goBack() {
  if (!history.length) return;
  forward.push(cwd);
  const prev = history.pop();
  void navigate(prev, { push: false, clearForward: false });
}
function goForward() {
  if (!forward.length) return;
  history.push(cwd);
  const next = forward.pop();
  void navigate(next, { push: false, clearForward: false });
}

function selectEntry(entry, e) {
  const multi = e && (e.ctrlKey || e.metaKey);
  const range = e && e.shiftKey && lastAnchor;
  if (range) {
    const list = visibleEntries();
    const a = list.findIndex((x) => x.path === lastAnchor);
    const b = list.findIndex((x) => x.path === entry.path);
    if (a >= 0 && b >= 0) {
      selection.clear();
      for (let i = Math.min(a, b); i <= Math.max(a, b); i++) selection.add(list[i].path);
    }
  } else if (multi) {
    if (selection.has(entry.path)) selection.delete(entry.path);
    else selection.add(entry.path);
    lastAnchor = entry.path;
  } else {
    selection.clear();
    selection.add(entry.path);
    lastAnchor = entry.path;
  }
  syncSelectionDom();
  updateStatus();
}

/** Selection mode: one tap toggles an entry; the status line keeps count. */
function toggleSelected(entry) {
  if (selection.has(entry.path)) selection.delete(entry.path);
  else selection.add(entry.path);
  lastAnchor = entry.path;
  syncSelectionDom();
  updateStatus();
}

function setSelectMode(on) {
  on = !!on;
  if (on === selectMode) return;
  selectMode = on;
  tileEl?.classList.toggle('is-selecting', on);
  if (doneBtn) doneBtn.hidden = !on;
  if (menuBtn) menuBtn.hidden = on;
  if (!on) { selection.clear(); syncSelectionDom(); updateStatus(); }
}

function openEntry(entry) {
  if (entry.kind === 'dir') { void navigate(entry.path); return; }
  // Desktop behaviour: double-click opens the file in the app that owns it.
  // If that app isn't installed, fall back to the quick-look preview.
  const plugin = pluginForFile(entry.name);
  if (plugin) {
    void openWithPlugin({ plugin, path: entry.path, name: entry.name }).then((ok) => {
      if (!ok) void openPreview(entry);
    });
    return;
  }
  void openPreview(entry);
}

function downloadEntry(entry) {
  const a = document.createElement('a');
  a.href = downloadUrl(entry.path);
  a.download = entry.name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  notify({
    app: 'Files',
    title: t('plugin.files.notify.downloading', null, 'Downloading'),
    body: entry.name,
    icon: 'ui/download',
    urgency: 'low',
    history: false, // the browser's own download list takes it from here
  });
}

/* ── search ─────────────────────────────────────────────────── */

/** Ctrl+F / Ctrl+L: the search field lives in the toolbar, so they focus it. */
function toggleSearch() {
  if (!searchInput) return;
  if (document.activeElement === searchInput) { exitSearch(); searchInput.blur(); return; }
  searchInput.focus();
  searchInput.select?.();
}
function exitSearch(quiet = false) {
  searchMode = false;
  query = '';
  if (searchInput) { window.clearTimeout(searchInput.__t); searchInput.value = ''; }
  if (!quiet) { entries = allEntries; selection.clear(); render(); }
}
async function runSearch(q) {
  query = q.trim();
  if (query.length < 2) {
    if (!query) { searchMode = false; entries = allEntries; render(); }
    return;
  }
  searchMode = true;
  try {
    const found = await apiSearch(query, '');
    if (!mounted || !searchMode || q.trim() !== query) return;
    entries = found;
    selection.clear();
    render();
  } catch (e) {
    toast(e.message || t('plugin.files.toast.searchFailed', null, 'Search failed'), { type: 'error' });
  }
}

/* ── view & menus ───────────────────────────────────────────── */

function setView(next) {
  view = next;
  localStorage.setItem('files.view', view);
  renderHeader();
  render();
}
function toggleView() {
  setView(view === 'grid' ? 'list' : 'grid');
}
function toggleHidden() {
  showHidden = !showHidden;
  localStorage.setItem('files.hidden', showHidden ? '1' : '0');
  render();
}

function openAppMenu(anchor) {
  const r = anchor.getBoundingClientRect();
  const trashed = isTrashPath(cwd);
  openContextMenu([
    { type: 'item', label: t('plugin.files.menu.newFolder', null, 'New folder'), icon: 'ui/folder-plus', onClick: () => void newFolder() },
    { type: 'item', label: t('plugin.files.menu.uploadFiles', null, 'Upload files…'), icon: 'ui/upload', onClick: pickUpload },
    { type: 'item', label: t('plugin.files.menu.sharedLinks', null, 'Shared links'), icon: 'ui/link', onClick: () => void openSharesDialog() },
    { type: 'item', label: t('plugin.files.menu.select', null, 'Select'), icon: 'ui/select-all', onClick: () => setSelectMode(true) },
    { type: 'separator' },
    { type: 'item', label: t('plugin.files.menu.showHidden', null, 'Show hidden files'), icon: 'ui/eye', checked: showHidden, onClick: toggleHidden },
    { type: 'item', label: t('plugin.files.menu.view', null, 'View'), icon: view === 'grid' ? 'ui/grid' : 'ui/list', onClick: toggleView },
    { type: 'item', label: t('plugin.files.menu.automount', null, 'Open drives automatically'), icon: 'ui/usb-drive', checked: volumesInfo.automount, disabled: !volumesInfo.can_mount, onClick: () => void toggleAutomount() },
    { type: 'separator' },
    { type: 'item', label: t('plugin.files.menu.emptyTrash', null, 'Empty Trash'), icon: 'ui/trash', danger: true, disabled: !trashed, onClick: () => void emptyTrash() },
  ], r.left, r.bottom + 6);
}

function openViewMenu(anchor) {
  const r = anchor.getBoundingClientRect();
  openContextMenu([
    { type: 'item', label: t('plugin.files.view.grid', null, 'Grid'), icon: 'ui/grid', checked: view === 'grid', onClick: () => setView('grid') },
    { type: 'item', label: t('plugin.files.view.list', null, 'List'), icon: 'ui/list', checked: view === 'list', onClick: () => setView('list') },
    { type: 'separator' },
    { type: 'item', label: t('plugin.files.menu.showHidden', null, 'Show hidden files'), icon: 'ui/eye', checked: showHidden, onClick: toggleHidden },
  ], r.left, r.bottom + 6);
}

function openPathMenu(anchor) {
  const r = anchor.getBoundingClientRect();
  // A narrow header names only the folder on screen: its parents open from here.
  const parents = headerEl?.classList.contains('is-compact')
    ? [...pathbarEl.querySelectorAll('button.files-path-crumb:not(.is-current)')].reverse().map((el) => ({
      type: 'item', label: el.textContent, icon: 'ui/folder', onClick: () => el.click(),
    }))
    : [];
  openContextMenu([
    ...parents,
    ...(parents.length ? [{ type: 'separator' }] : []),
    { type: 'item', label: t('plugin.files.menu.newFolder', null, 'New folder'), icon: 'ui/folder-plus', onClick: () => void newFolder() },
    { type: 'item', label: t('plugin.files.menu.uploadFiles', null, 'Upload files…'), icon: 'ui/upload', onClick: pickUpload },
    { type: 'separator' },
    { type: 'item', label: t('plugin.files.menu.copyPath', null, 'Copy path'), icon: 'ui/copy', onClick: () => copyPath() },
    { type: 'item', label: t('plugin.files.bookmark.add', null, 'Add to sidebar'), icon: 'ui/pin', checked: isBookmarked(cwd), disabled: !canBookmark(cwd), onClick: () => void toggleBookmark(cwd) },
    { type: 'item', label: t('plugin.files.menu.showHidden', null, 'Show hidden files'), icon: 'ui/eye', checked: showHidden, onClick: toggleHidden },
  ], r.left, r.bottom + 6);
}

function copyPath() {
  // The central clipboard service records this in the top-bar history.
  void copyText(targetDir() || t('plugin.files.place.home', null, 'Home'), { source: 'files' }).then((ok) => {
    toast(ok
      ? t('plugin.files.toast.pathCopied', null, 'Path copied')
      : t('plugin.files.toast.clipboardUnavailable', null, 'Clipboard unavailable'),
    ok ? undefined : { type: 'error' });
  });
}

/* ── mutations ──────────────────────────────────────────────── */

async function newFolder() {
  const directory = targetDir();
  const name = await promptDialog(t('plugin.files.dialog.newFolderTitle', null, 'New folder name'),
    t('plugin.files.dialog.newFolderDefault', null, 'New folder'));
  if (!name) return;
  try {
    await apiMkdir(joinPath(directory, name));
    await refresh();
    toast(t('plugin.files.toast.created', { name }, `Created “${name}”`));
  } catch (e) {
    toast(e.message || t('plugin.files.toast.createFailed', null, 'Could not create folder'), { type: 'error' });
  }
}
async function pickUpload() {
  const files = await pickFiles({ multiple: true });
  if (files.length) void uploadFiles(files);
}
async function uploadFiles(files) {
  let ok = 0;
  const dir = targetDir();
  for (const file of files) {
    try {
      await apiFetch(`/api/files/upload?path=${enc(dir)}&name=${enc(file.name)}`, { method: 'POST', body: file });
      ok++;
    } catch (_) {
      toast(t('plugin.files.toast.uploadFailed', { name: file.name }, `Upload failed: ${file.name}`), { type: 'error' });
    }
  }
  if (ok) {
    notify({
      app: 'Files',
      title: t('plugin.files.notify.uploadComplete', null, 'Upload complete'),
      body: tp('plugin.files.notify.uploaded', ok, null, `${ok} files added`),
      icon: 'ui/upload',
      urgency: 'low',
      plugin: FILES_PLUGIN,
      open: { path: dir },
    });
    await refresh();
  }
}
async function renameEntry(entry) {
  const name = await promptDialog(t('plugin.files.dialog.renameTitle', null, 'Rename to'), entry.name);
  if (!name || name === entry.name) return;
  try {
    await apiRename(entry.path, joinPath(parentOf(entry.path), name));
    await refresh();
    if (entry.kind === 'dir' && userBookmarks.some((b) => b.path === entry.path || b.path.startsWith(`${entry.path}/`))) void loadBookmarks();
    toast(t('plugin.files.toast.renamed', { name }, `Renamed to “${name}”`));
  } catch (e) {
    toast(e.message || t('plugin.files.toast.renameFailed', null, 'Could not rename'), { type: 'error' });
  }
}
async function removeEntries(list, permanent) {
  if (!list.length) return;
  // A drive has no Trash: deleting there is always permanent.
  permanent = permanent || list.some((entry) => isVolumePath(entry.path));
  const label = list.length === 1
    ? (permanent
      ? t('plugin.files.dialog.deleteOne', { name: list[0].name }, `Permanently delete “${list[0].name}”?`)
      : t('plugin.files.dialog.trashOne', { name: list[0].name }, `Move “${list[0].name}” to Trash?`))
    : (permanent
      ? tp('plugin.files.dialog.deleteMany', list.length, null, `Permanently delete ${list.length} items?`)
      : tp('plugin.files.dialog.trashMany', list.length, null, `Move ${list.length} items to Trash?`));
  if (!await confirmDialog(label)) return;
  let ok = 0;
  for (const entry of list) {
    try { await apiDelete(entry.path); ok++; } catch (_) { /* keep going */ }
  }
  selection.clear();
  await refresh();
  // Clearing out several files at once counts for a child's "Tidy desk".
  if (ok >= 5) familyEvent('tidy');
  if (ok) {
    if (permanent) toast(tp('plugin.files.toast.deleted', ok, null, `Deleted ${ok} items`));
    else notify({
      app: 'Files',
      title: t('plugin.files.notify.movedToTrash', null, 'Moved to Trash'),
      body: tp('plugin.files.notify.movedItems', ok, null, `${ok} items`),
      icon: 'ui/trash',
      urgency: 'low',
      plugin: FILES_PLUGIN,
      open: { path: '.Trash' },
    });
  }
}
async function restoreEntries(list) {
  let ok = 0;
  for (const entry of list) {
    try { await apiRestore(entry.name); ok++; } catch (e) { toast(e.message || t('plugin.files.toast.restoreFailed', null, 'Could not restore'), { type: 'error' }); }
  }
  selection.clear();
  await refresh();
  if (ok) toast(tp('plugin.files.toast.restored', ok, null, `Restored ${ok} items`));
}
async function emptyTrash() {
  if (!await confirmDialog(t('plugin.files.dialog.emptyTrash', null, 'Empty the Trash? This cannot be undone.'))) return;
  try {
    await apiEmptyTrash();
    familyEvent('tidy');
    await refresh();
    toast(t('plugin.files.toast.trashEmptied', null, 'Trash emptied'));
  } catch (e) {
    toast(e.message || t('plugin.files.toast.emptyTrashFailed', null, 'Could not empty the Trash'), { type: 'error' });
  }
}

/* ── quick look ─────────────────────────────────────────────── */

let previewApi = null;
let previewIndex = -1;
let previewOpenedAt = 0;

/** Everything the quick look can step through: the visible files, no folders. */
function previewItems() {
  return visibleEntries().filter((e) => e.kind !== 'dir');
}

function closePreview() {
  const api = previewApi;
  previewApi = null;
  previewIndex = -1;
  if (!api) return;
  stopPreviewMedia(api.stage);
  api.close();
}

/** Leaving a file (or the quick look) must not leave its sound running: a
 *  detached <audio>/<video> keeps playing on its own. */
function stopPreviewMedia(stage) {
  for (const media of stage?.querySelectorAll?.('audio,video') || []) {
    try { media.pause(); } catch (_) { /* already gone */ }
  }
}

/**
 * Space / `Sushi`-style quick look. A bare overlay rather than a window: the
 * file itself is the surface — no frame, no padding — with the side arrows
 * appearing on hover and the details riding a gradient mixed from the theme's
 * own canvas (so the scrim follows every theme).
 */
async function openPreview(entry, index = -1) {
  closePreview();   // first: closing resets the step position
  const list = previewItems();
  previewIndex = index >= 0 ? index : list.findIndex((e) => e.path === entry.path);
  let api;
  api = modal({
    label: entry.name,
    removeOnClose: true,
    onClose: () => {
      if (previewApi === api) previewApi = null;
    },
  });
  api.el.classList.add('files-look');
  api.card.classList.add('files-look-surface');
  api.body.remove();

  api.stage = document.createElement('div');
  api.stage.className = 'files-look-stage';
  api.arrows = lookArrows();
  api.info = lookInfo();
  api.card.append(api.stage, api.arrows, api.info.el);
  previewApi = api;
  api.open();
  previewOpenedAt = Date.now();
  await showPreview(entry);
}

/** Show one file in place. Stepping reuses the open overlay, so the pointer
 *  that revealed an arrow never loses it between two files. */
async function showPreview(entry) {
  const api = previewApi;
  if (!api) return;
  const list = previewItems();
  const what = entry.kind === 'dir' ? t('plugin.files.status.folder', null, 'Folder') : formatSize(entry.size);
  api.info.name.textContent = entry.name || baseName(entry.path);
  api.info.meta.textContent = `${entry.path || homeLabel} · ${what}${entry.modified ? ` · ${formatWhen(entry.modified)}` : ''}`;
  api.info.note.textContent = entry.is_image
    ? t('plugin.files.preview.zoomHint', null, 'Click image to zoom')
    : tp('plugin.files.preview.navHint', Math.max(1, list.length), null, `${list.length} items · ← → to move`);
  api.arrows.classList.toggle('hidden', list.length < 2);
  // A player keeps its own controls along the bottom edge: the details sit
  // above them rather than under the bar.
  api.card.classList.toggle('is-media', !!(entry.is_video || entry.is_audio));

  // A fresh view per file: a fetch still in flight for the previous one then
  // lands in a detached node instead of on top of the new file.
  stopPreviewMedia(api.stage);
  api.stage.textContent = '';
  const view = document.createElement('div');
  view.className = 'files-look-view';
  api.stage.appendChild(view);
  try {
    await fillPreview(view, entry);
  } catch (_) { /* keep the preview up even if a file fails */ }
}

function stepPreview(dir, list) {
  if (!list.length || !previewApi) return;
  previewIndex = (previewIndex + dir + list.length) % list.length;
  const entry = list[previewIndex];
  selectEntry(entry, null);
  void showPreview(entry);
}

/** The two side arrows: hidden until the pointer is over the preview. */
function lookArrows() {
  const wrap = document.createElement('div');
  wrap.className = 'files-look-arrows';
  wrap.append(
    lookArrow('prev', 'ui/chevron-left', t('plugin.files.preview.prev', null, 'Previous file'),
      () => stepPreview(-1, previewItems())),
    lookArrow('next', 'ui/chevron-right', t('plugin.files.preview.next', null, 'Next file'),
      () => stepPreview(1, previewItems())),
  );
  return wrap;
}

function lookArrow(dir, iconName, label, onClick) {
  const btn = iconButton({ icon: iconName, label, onClick });
  btn.classList.add('files-look-arrow', `is-${dir}`);
  return btn;
}

/** The scrim: file name, where it lives, and what the viewer can do. */
function lookInfo() {
  const info = document.createElement('div');
  info.className = 'files-look-info';
  const titles = document.createElement('div');
  titles.className = 'files-look-titles';
  const name = document.createElement('span');
  name.className = 'files-look-name';
  const meta = document.createElement('span');
  meta.className = 'files-look-meta';
  const note = document.createElement('span');
  note.className = 'files-look-note';
  titles.append(name, meta);
  info.append(titles, note);
  return { el: info, name, meta, note };
}
function fmtClock(secs) {
  if (!Number.isFinite(secs) || secs < 0) secs = 0;
  const total = Math.floor(secs);
  const s = total % 60;
  const m = Math.floor(total / 60) % 60;
  const h = Math.floor(total / 3600);
  const mm = h ? String(m).padStart(2, '0') : String(m);
  return `${h ? `${h}:` : ''}${mm}:${String(s).padStart(2, '0')}`;
}

async function videoInfo(rel) {
  try {
    const res = await apiFetch(videoInfoUrl(rel));
    return res?.data || null;
  } catch (_) { return null; }
}

/** How long the player's controls stay up after the last pointer move. */
const PLAYER_IDLE_MS = 2600;

/**
 * The in-app media player, shared by video and music previews. The stream is
 * byte-ranged from `/raw`; the controls are the app's own (QuickTime-style
 * overlay) — no browser default chrome and no dependency on
 * QuickTime/AVFoundation. Video gets an ffmpeg still as its poster; if the
 * webview can't decode the codec the poster stays and the player says so
 * rather than going blank. The file is never re-encoded.
 *
 * `{ audio: true }` swaps the `<video>` stage for an album-art panel on a
 * `<audio>` element, reusing every control and behaviour below unchanged.
 */
function buildMediaPlayer(entry, { audio = false } = {}) {
  const wrap = document.createElement('div');
  wrap.className = 'files-player' + (audio ? ' files-player--audio' : '');

  const media = document.createElement(audio ? 'audio' : 'video');
  media.className = 'files-player-media';
  media.preload = 'metadata';
  media.autoplay = true;
  if (!audio) {
    media.playsInline = true;
    media.poster = videoFrameUrl(entry.path, 1, 640);
  }
  // Audio is fetched whole and played from a blob URL (see `loadAudio`) — the
  // same path the spoken replies use. A local file played through the media
  // element's own streaming pipeline stalls this webview for the length of the
  // fetch; video keeps that pipeline deliberately (files can be large, and a
  // streaming <video> is exactly what it is for).
  if (!audio) media.src = rawUrl(entry.path);

  let duration = 0;
  let scrubbing = false;
  let rafId = null;

  const bar = toolbar([], { className: 'files-player-bar' });

  // Icon buttons from the library; `setIcon` repaints their own icon node
  // (on the button itself it replaced the whole content and could blank it).
  const playBtn = iconButton({ icon: 'ui/play', iconSize: 16, label: t('plugin.files.player.play', null, 'Play'),
    onClick: () => togglePlay() });
  playBtn.classList.add('files-player-btn', 'files-player-play');
  const playIcon = playBtn.querySelector('.ui-icon');

  const curEl = document.createElement('span');
  curEl.className = 'files-player-time';
  curEl.textContent = '0:00';

  const seek = uiSlider();
  seek.min = '0';
  seek.max = '1000';
  seek.step = '1';
  seek.value = '0';
  seek.classList.add('files-player-seek');
  seek.setAttribute('aria-label', t('plugin.files.player.seek', null, 'Seek'));

  const durEl = document.createElement('span');
  durEl.className = 'files-player-time';
  durEl.textContent = '0:00';

  const muteBtn = iconButton({ icon: 'ui/volume', iconSize: 16, label: t('plugin.files.player.mute', null, 'Mute'), onClick: () => {
    media.muted = !media.muted;
    if (!media.muted && media.volume === 0) media.volume = 0.6;
    syncVolume();
  } });
  muteBtn.classList.add('files-player-btn');

  // The level slides out of the speaker button under the pointer.
  const volume = uiSlider();
  volume.min = '0';
  volume.max = '100';
  volume.step = '1';
  volume.classList.add('files-player-volume');
  volume.setAttribute('aria-label', t('plugin.files.player.volume', null, 'Volume'));
  volume.addEventListener('input', () => {
    media.volume = Number(volume.value) / 100;
    media.muted = media.volume === 0;
    syncVolume();
  });
  const volumeGroup = document.createElement('div');
  volumeGroup.className = 'files-player-vol';
  volumeGroup.append(muteBtn, volume);

  function syncVolume() {
    const silent = media.muted || media.volume === 0;
    muteBtn.classList.toggle('is-muted', silent);
    const level = silent ? 0 : Math.round(media.volume * 100);
    volume.value = String(level);
    volume.style.setProperty('--fill', `${level}%`);
  }
  media.addEventListener('volumechange', syncVolume);

  const fsBtn = iconButton({ icon: 'ui/expand', iconSize: 16,
    label: t('plugin.files.player.fullscreen', null, 'Full screen'), onClick: () => toggleFullscreen() });
  fsBtn.classList.add('files-player-btn');
  const fsIcon = fsBtn.querySelector('.ui-icon');

  bar.append(playBtn, curEl, seek, durEl, volumeGroup, fsBtn);

  // A big round play button in the middle while the file is paused.
  const bigPlay = document.createElement('button');
  bigPlay.type = 'button';
  bigPlay.className = 'files-player-big';
  bigPlay.setAttribute('aria-label', t('plugin.files.player.play', null, 'Play'));
  const bigIcon = icon('ui/play', { size: 28 });
  bigPlay.appendChild(bigIcon);
  bigPlay.addEventListener('click', (event) => {
    event.stopPropagation();
    togglePlay();
  });

  // The controls are a hover affordance: they follow the pointer and step out
  // of the way once it rests — but only while the file is playing, since a
  // paused player is exactly when you reach for them.
  let hideTimer = null;
  let pointerOverBar = false;
  function showBar() {
    wrap.classList.remove('is-idle');
    scheduleHideBar();
  }
  function scheduleHideBar() {
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => {
      if (pointerOverBar || media.paused) return;
      wrap.classList.add('is-idle');
    }, PLAYER_IDLE_MS);
  }
  wrap.addEventListener('pointermove', showBar);
  wrap.addEventListener('pointerenter', showBar);
  wrap.addEventListener('pointerleave', scheduleHideBar);
  bar.addEventListener('pointerenter', () => { pointerOverBar = true; showBar(); });
  bar.addEventListener('pointerleave', () => { pointerOverBar = false; scheduleHideBar(); });

  const errorBox = document.createElement('div');
  errorBox.className = 'files-player-error hidden';

  function togglePlay() {
    if (audio && !media.getAttribute('src')) { void loadAudio(); return; }
    if (media.paused) media.play().catch(() => { /* codec unsupported */ });
    else media.pause();
  }
  let audioLoaded = false;
  async function loadAudio() {
    if (audioLoaded) return;
    audioLoaded = true;
    playBtn.disabled = true;
    try {
      const res = await fetch(rawUrl(entry.path));
      if (!res.ok) throw new Error(`load failed (${res.status})`);
      media.src = URL.createObjectURL(await res.blob());
    } catch (_) {
      // Fall back to streaming the file through the media pipeline.
      media.src = rawUrl(entry.path);
    } finally {
      playBtn.disabled = false;
    }
  }
  function toggleFullscreen() {
    if (document.fullscreenElement) document.exitFullscreen?.();
    else if (wrap.requestFullscreen) wrap.requestFullscreen();
    else media.webkitEnterFullscreen?.();
  }
  function syncPlay() {
    void setIcon(playIcon, media.paused ? 'ui/play' : 'ui/pause', { size: 16 });
    wrap.classList.toggle('is-paused', media.paused);
    showBar();   // play/pause is worth seeing; paused keeps the bar up
  }
  function syncFullscreen() {
    const on = document.fullscreenElement === wrap;
    wrap.classList.toggle('is-fullscreen', on);
    void setIcon(fsIcon, on ? 'ui/compress' : 'ui/expand', { size: 16 });
  }
  document.addEventListener('fullscreenchange', () => {
    if (wrap.isConnected) syncFullscreen();
  });
  function paintSeek() {
    seek.style.setProperty('--fill', `${Number(seek.value) / 10}%`);
  }
  function syncTime() {
    if (!scrubbing) {
      if (Number.isFinite(media.duration) && media.duration > 0) duration = media.duration;
      const pos = duration ? (media.currentTime / duration) * 1000 : 0;
      seek.value = String(Math.max(0, Math.min(1000, Math.round(pos))));
      paintSeek();
      curEl.textContent = fmtClock(media.currentTime);
    }
    durEl.textContent = fmtClock(duration);
  }

  // Drive the scrubber from `requestAnimationFrame` while playing: the native
  // `timeupdate` event fires only ~4×/s, which is why the knob jumped in steps.
  function tick() {
    rafId = null;
    syncTime();
    if (!media.paused && !media.ended) rafId = requestAnimationFrame(tick);
  }
  function startTick() { if (rafId == null) rafId = requestAnimationFrame(tick); }
  function stopTick() { if (rafId != null) { cancelAnimationFrame(rafId); rafId = null; } }

  media.addEventListener('loadedmetadata', () => { syncTime(); syncPlay(); });
  media.addEventListener('timeupdate', syncTime); // fallback when rAF is throttled
  media.addEventListener('seeked', syncTime);
  media.addEventListener('play', () => { syncPlay(); startTick(); });
  media.addEventListener('playing', startTick);
  media.addEventListener('pause', () => { syncPlay(); stopTick(); syncTime(); });
  media.addEventListener('ended', () => { syncPlay(); stopTick(); });
  media.addEventListener('error', async () => {
    const meta = await videoInfo(entry.path);
    const codec = (audio ? meta?.audio_codec : meta?.video_codec);
    const label = codec ? String(codec).toUpperCase() : t('plugin.files.player.thisFormat', null, 'This format');
    errorBox.textContent = t('plugin.files.player.cannotDecode', { codec: label },
      `${label} can't be decoded by this browser.`);
    errorBox.classList.remove('hidden');
  });

  seek.addEventListener('pointerdown', () => { scrubbing = true; });
  seek.addEventListener('input', () => {
    paintSeek();
    if (duration) curEl.textContent = fmtClock((Number(seek.value) / 1000) * duration);
  });
  const commitSeek = () => {
    scrubbing = false;
    if (duration) { try { media.currentTime = (Number(seek.value) / 1000) * duration; } catch (_) { /* ignore */ } }
  };
  seek.addEventListener('change', commitSeek);
  seek.addEventListener('pointerup', commitSeek);

  if (audio) {
    const art = document.createElement('div');
    art.className = 'files-player-art';
    art.appendChild(icon('ui/music', { size: 72 }));
    art.addEventListener('click', togglePlay);
    wrap.append(media, art, bigPlay, errorBox, bar);
  } else {
    media.addEventListener('click', togglePlay);
    media.addEventListener('dblclick', toggleFullscreen);
    wrap.append(media, bigPlay, errorBox, bar);
  }
  wrap.classList.add('is-paused');
  syncVolume();
  paintSeek();

  // Autoplay on preview. Webviews may block *sound* autoplay without a direct
  // gesture, so if the first attempt is rejected we retry muted (always
  // allowed) and the user unmutes with the speaker button.
  function tryAutoplay() {
    if (!media.getAttribute('src')) return;
    if (!media.paused) return;
    const started = media.play();
    if (started && typeof started.catch === 'function') {
      started.catch(() => {
        if (media.muted) return;
        media.muted = true;
        syncVolume();
        media.play().catch(() => { /* codec unsupported */ });
      });
    }
  }
  media.addEventListener('loadeddata', tryAutoplay);
  media.addEventListener('canplay', tryAutoplay);
  if (audio) void loadAudio();
  setTimeout(tryAutoplay, 0);

  // Duration from ffprobe so the timeline is correct before playback starts.
  void videoInfo(entry.path).then((meta) => {
    const d = Number(meta?.duration);
    if (Number.isFinite(d) && d > 0) {
      if (!duration) duration = d;
      durEl.textContent = fmtClock(d);
    }
  });
  return wrap;
}

/** Paint one file into the quick look's view. Navigation lives outside this
 *  (the side arrows), so a file only ever fills the surface. */
async function fillPreview(view, entry) {
  if (entry.kind !== 'dir' && isArchiveName(entry.name)) {
    await renderArchiveInto(view, entry);
    return;
  }
  if (entry.is_image) {
    const img = document.createElement('img');
    img.className = 'files-preview-img';
    img.src = rawUrl(entry.path);
    img.addEventListener('click', () => img.classList.toggle('is-zoomed'));
    view.appendChild(img);
    return;
  }
  if (entry.is_pdf) {
    const box = document.createElement('div');
    box.className = 'files-preview-pdf';
    view.appendChild(box);
    await renderPdfInto(box, entry.path);
    return;
  }
  if (entry.is_video) {
    view.appendChild(buildMediaPlayer(entry));
    return;
  }
  if (entry.is_audio) {
    view.appendChild(buildMediaPlayer(entry, { audio: true }));
    return;
  }
  if (entry.is_office) {
    const box = document.createElement('div');
    box.className = 'files-preview-doc';
    box.textContent = t('plugin.files.preview.loading', null, 'Loading…');
    view.appendChild(box);
    try {
      renderOfficePreview(box, await apiRender(entry.path));
    } catch (e) {
      box.textContent = t('plugin.files.preview.cannotPreview', { message: e.message }, `Cannot preview: ${e.message}`);
    }
    return;
  }
  if (entry.is_text) {
    const isCode = /^(rs|py|js|mjs|cjs|ts|tsx|jsx|json|toml|yaml|yml|sh|zsh|bash|css|html|htm|xml|sql|ini|conf|cfg|log)$/.test(entry.ext || '');
    const pre = document.createElement('pre');
    pre.className = 'files-preview-text' + (isCode ? ' files-preview-text--code' : '');
    pre.textContent = t('plugin.files.preview.loading', null, 'Loading…');
    view.appendChild(pre);
    try {
      pre.textContent = (await apiRead(entry.path)) || (await apiText(entry.path));
    } catch (e) {
      pre.textContent = t('plugin.files.preview.cannotPreview', { message: e.message }, `Cannot preview: ${e.message}`);
    }
    return;
  }
  const box = document.createElement('div');
  box.className = 'files-preview-unknown';
  box.appendChild(icon(entryIcon(entry), { size: 48 }));
  const p = document.createElement('p');
  p.textContent = t('plugin.files.preview.noneForType', null, 'No preview for this file type.');
  const dl = button({ label: t('plugin.files.preview.download', null, 'Download'), icon: 'ui/download', onClick: () => downloadEntry(entry) });
  box.append(p, dl);
  view.appendChild(box);
}
let pdfPage = 1;
function renderOfficePreview(box, data) {
  box.innerHTML = '';
  if (!data) { box.textContent = t('plugin.files.preview.none', null, 'No preview'); return; }
  if (data.format === 'doc') {
    const doc = document.createElement('div');
    doc.className = 'files-doc';
    doc.innerHTML = data.html || '';
    sanitizeDocHtml(doc);
    box.appendChild(doc);
    return;
  }
  if (data.format === 'sheet') {
    const grid = Array.isArray(data.grid) ? data.grid : [];
    const cols = grid.reduce((m, r) => Math.max(m, (r || []).length), 0);
    const wrap = document.createElement('div');
    wrap.className = 'files-sheet-wrap';
    const table = document.createElement('table');
    table.className = 'files-sheet';
    grid.forEach((row, r) => {
      const tr = document.createElement('tr');
      for (let c = 0; c < cols; c++) {
        const cell = document.createElement(r === 0 ? 'th' : 'td');
        cell.textContent = (row && row[c] != null) ? row[c] : '';
        tr.appendChild(cell);
      }
      table.appendChild(tr);
    });
    wrap.appendChild(table);
    box.appendChild(wrap);
    return;
  }
  if (data.format === 'slides') {
    const slides = Array.isArray(data.slides) ? data.slides : [];
    const wrap = document.createElement('div');
    wrap.className = 'files-slides';
    slides.forEach((s, i) => {
      const slide = document.createElement('div');
      slide.className = 'files-slide';
      const num = document.createElement('div');
      num.className = 'files-slide-num';
      num.textContent = String(i + 1);
      const body = document.createElement('div');
      body.className = 'files-slide-body';
      if (s.title) { const h = document.createElement('div'); h.className = 'files-slide-title'; h.textContent = s.title; body.appendChild(h); }
      if (s.subtitle) { const p = document.createElement('div'); p.className = 'files-slide-sub'; p.textContent = s.subtitle; body.appendChild(p); }
      if (Array.isArray(s.bullets)) {
        for (const b of s.bullets) { const li = document.createElement('div'); li.className = 'files-slide-bullet'; li.textContent = `• ${b}`; body.appendChild(li); }
      }
      if (s.body) { const p = document.createElement('div'); p.className = 'files-slide-text'; p.textContent = s.body; body.appendChild(p); }
      slide.append(num, body);
      wrap.appendChild(slide);
    });
    box.appendChild(wrap);
    return;
  }
  box.textContent = t('plugin.files.preview.none', null, 'No preview');
}

/** The ODT HTML comes from our own converter (escaped text, limited tags), but
 *  strip anything executable and unsafe link schemes before injecting it. */
function sanitizeDocHtml(root) {
  for (const el of root.querySelectorAll('script,img,iframe,object,embed,style,link')) el.remove();
  for (const a of root.querySelectorAll('a')) {
    const href = a.getAttribute('href') || '';
    if (/^(https?:|mailto:|#|\/)/i.test(href)) {
      a.target = '_blank';
      a.rel = 'noopener noreferrer';
    } else {
      a.removeAttribute('href');
    }
  }
  return root;
}

async function renderPdfInto(host, rel) {
  pdfPage = 1;
  host.innerHTML = '';
  const canvas = await renderPdfPage(rel, pdfPage, 900);
  if (!canvas) { host.textContent = t('plugin.files.preview.pdfFailed', null, 'Could not render PDF'); return; }
  const pageBox = document.createElement('div');
  pageBox.className = 'files-preview-pdf-page';
  pageBox.appendChild(canvas);
  const controls = document.createElement('div');
  controls.className = 'files-preview-pdf-nav';
  const prev = button({ icon: 'ui/chevron-left', variant: 'ghost', onClick: () => { pdfPage = Math.max(1, pdfPage - 1); void redraw(); } });
  prev.classList.add('ui-btn--icon');
  const label = document.createElement('span'); label.className = 'files-preview-page';
  label.textContent = t('plugin.files.preview.page', { n: pdfPage }, `Page ${pdfPage}`);
  const next = button({ icon: 'ui/chevron-right', variant: 'ghost', onClick: () => { pdfPage += 1; void redraw(); } });
  next.classList.add('ui-btn--icon');
  controls.append(prev, label, next);
  host.append(pageBox, controls);
  async function redraw() {
    const c = await renderPdfPage(rel, pdfPage, 900);
    if (!c) return;
    pageBox.innerHTML = '';
    pageBox.appendChild(c);
    label.textContent = t('plugin.files.preview.page', { n: pdfPage }, `Page ${pdfPage}`);
  }
}

/* ── ambient glow ───────────────────────────────────────────── */

function updateGlow() {
  if (!tileEl) return;
  const hue = Math.abs(hash(cwd || 'Home')) % 360;
  setTileGlow(tileEl, glowGradient(`hsl(${hue} 55% 55%)`, `hsl(${(hue + 200) % 360} 45% 24%)`));
  const image = allEntries.find((e) => e.is_image);
  if (image) void setTileGlowFromUrl(tileEl, rawUrl(image.path), { size: 320, blur: 7 }).catch(() => {});
}
function hash(s) {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  return h;
}

/* ── lifecycle ──────────────────────────────────────────────── */

export function mountFilesTile() {
  if (tileEl) return tileEl;

  homeLabel = t('plugin.files.place.home', null, 'Home');
  tileEl = document.createElement('section');
  tileEl.className = 'tile files-tile';
  tileEl.dataset.plugin = FILES_PLUGIN;

  shellEl = document.createElement('div');
  shellEl.className = 'files-shell';

  buildHeader();
  buildSidebar();

  const main = document.createElement('div');
  main.className = 'files-main';

  contentEl = document.createElement('div');
  contentEl.className = 'files-content';
  main.appendChild(contentEl);

  statusEl = document.createElement('div');
  statusEl.className = 'files-statusline';
  statusCountEl = document.createElement('span');
  statusSizeEl = document.createElement('span');
  statusEl.append(statusCountEl, statusSizeEl);
  main.appendChild(statusEl);

  shellEl.append(sidebarEl, main);
  // The bar first (the tile manager merges it with the title row), the thumb
  // row last (shown on a phone only).
  tileEl.append(headerEl, shellEl);

  contentEl.addEventListener('click', () => {
    selection.clear();
    syncSelectionDom();
    updateStatus();
  });
  // The gallery's rows fill the width: a resize lays them out again.
  if (typeof ResizeObserver !== 'undefined') {
    resizeObserver = new ResizeObserver(scheduleGalleryLayout);
    resizeObserver.observe(contentEl);
  }
  window.addEventListener('iconset:change', renderPlaces);

  // Drag & drop upload. A file dragged from a Files window carries its
  // path (SHINY_FILE_MIME): it is already on the machine, so dropping it
  // here uploads nothing.
  const fromFiles = (e) => [...(e.dataTransfer?.types || [])].includes(SHINY_FILE_MIME);
  tileEl.addEventListener('dragover', (e) => {
    if (fromFiles(e)) return;
    e.preventDefault();
    tileEl.classList.add('files-tile--drop');
  });
  tileEl.addEventListener('dragleave', () => tileEl.classList.remove('files-tile--drop'));
  tileEl.addEventListener('drop', (e) => {
    e.preventDefault();
    tileEl.classList.remove('files-tile--drop');
    if (fromFiles(e)) return;
    const files = [...(e.dataTransfer?.files || [])];
    if (files.length && !isTrashPath(cwd)) void uploadFiles(files);
  });
  tileEl.tabIndex = 0;

  mounted = true;
  ensureStylesheet();
  void refreshVolumes();
  void loadBookmarks();
  // A hand-off that arrived before the window mounted (a notification's
  // folder, core's openPluginWith): open on that folder.
  // `reveal` names a file: its folder opens with the file selected.
  const handOff = window.__pendingPluginFocus;
  const handOffPath = typeof handOff?.reveal === 'string' && handOff.reveal ? handOff.reveal : handOff?.path;
  if (!pendingReveal && handOff?.name === FILES_PLUGIN && typeof handOffPath === 'string' && handOffPath
    && Date.now() - (handOff.ts || 0) < 60000) {
    window.__pendingPluginFocus = null;
    pendingReveal = handOffPath;
    pendingRevealDir = handOffPath === handOff.path;
  }
  if (pendingReveal) {
    const path = pendingReveal;
    const dir = pendingRevealDir;
    pendingReveal = null;
    pendingRevealDir = false;
    void revealFile({ path, dir });
  } else {
    void load();
  }
  return tileEl;
}

/** The window's own sheet for the archive browser: see plugin.css. */
function ensureStylesheet() {
  const id = 'files-plugin-css';
  if (!document.head || document.getElementById(id)) return;
  const link = document.createElement('link');
  link.id = id;
  link.rel = 'stylesheet';
  link.href = `/plugins/${FILES_PLUGIN}/plugin.css`;
  document.head.appendChild(link);
}

export function unmountFilesTile() {
  mounted = false;
  closePreview();
  observer?.disconnect();
  observer = null;
  resizeObserver?.disconnect();
  resizeObserver = null;
  if (layoutFrame) cancelAnimationFrame(layoutFrame);
  layoutFrame = 0;
  gallery = null;
  window.removeEventListener('iconset:change', renderPlaces);
  tileEl?.remove();
  tileEl = null; shellEl = null; sidebarEl = null; placesEl = null;
  headerEl = null; pathbarEl = null; contentEl = null; statusEl = null;
  statusCountEl = null; statusSizeEl = null; searchWrap = null; searchInput = null;
  viewBtn = null; navBack = null; navFwd = null; menuBtn = null; doneBtn = null;
  filterEl = null; railToggle = null; typeFilter = 'all';
  selectMode = false; shownCount = 0; revealNext = false;
  allEntries = []; entries = []; selection.clear(); lastAnchor = null;
  history = []; forward = []; searchMode = false; query = '';
  textCache.clear(); thumbCache.clear(); renderCache.clear();
}

export function getFilesTileElement() {
  return tileEl;
}

/* ── keyboard ───────────────────────────────────────────────── */

function inTextInput() {
  const tag = document.activeElement?.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA';
}
function onKeyDown(e) {
  if (!tileEl?.isConnected) return;
  if (e.repeat) return;           // ignore held-key repeats (Space must not toggle)
  const active = document.activeElement;
  const inside = tileEl.contains(active) || previewApi;
  if (!inside && !tileEl.matches(':hover')) return;
  const mod = e.ctrlKey || e.metaKey;

  if (inTextInput()) {
    if (e.key === 'Escape' && searchMode) { e.preventDefault(); exitSearch(); }
    return;
  }
  if (previewApi) {
    const list = visibleEntries().filter((x) => x.kind !== 'dir');
    if (e.key === 'ArrowLeft') { e.preventDefault(); void stepPreview(-1, list); }
    else if (e.key === 'ArrowRight') { e.preventDefault(); void stepPreview(1, list); }
    else if (e.key === ' ') { e.preventDefault(); if (Date.now() - previewOpenedAt > 200) closePreview(); }
    else if (e.key === 'Escape') closePreview();
    return;
  }

  if (mod) {
    switch (e.key) {
      case '1': e.preventDefault(); setView('list'); return;
      case '2': e.preventDefault(); setView('grid'); return;
      case 'f': e.preventDefault(); toggleSearch(); return;
      case 'h': e.preventDefault(); toggleHidden(); return;
      case 'd': {
        // GNOME's "bookmark this location": the selected folder, or the one on screen.
        e.preventDefault();
        const first = selectionEntries()[0];
        const folder = first?.kind === 'dir' ? first.path : cwd;
        if (canBookmark(folder)) void toggleBookmark(folder);
        return;
      }
      case 'l': e.preventDefault(); toggleSearch(); return;
      case 'n': if (e.shiftKey) { e.preventDefault(); void newFolder(); } return;
      case 'a': {
        e.preventDefault();
        selection = new Set(visibleEntries().map((x) => x.path));
        syncSelectionDom(); updateStatus();
        return;
      }
      default: break;
    }
  }

  const trashed = isTrashPath(cwd);

  switch (e.key) {
    case 'Escape': { if (selectMode) { e.preventDefault(); setSelectMode(false); } return; }
    case 'Enter': {
      if (!selection.size) return;
      e.preventDefault();
      const first = selectionEntries()[0];
      if (first) openEntry(first);
      return;
    }
    case ' ': {
      if (!selection.size) return;
      e.preventDefault();
      const first = selectionEntries()[0];
      if (first) void openPreview(first);
      return;
    }
    case 'ArrowDown': e.preventDefault(); moveSelection(1); return;
    case 'ArrowUp': e.preventDefault(); moveSelection(-1); return;
    case 'ArrowRight': { e.preventDefault(); const first = selectionEntries()[0]; if (first?.kind === 'dir') void navigate(first.path); return; }
    case 'ArrowLeft': e.preventDefault(); goUp(); return;
    case 'F2': { if (trashed) return; const first = selectionEntries()[0]; if (first) { e.preventDefault(); void renameEntry(first); } return; }
    case 'Delete':
    case 'Backspace': { if (selection.size) { e.preventDefault(); void removeEntries(selectionEntries(), trashed || isVolumePath(cwd)); } return; }
    default: break;
  }
}

/* ── AI wiring ──────────────────────────────────────────────── */

function onAgentActions(e) {
  const actions = e.detail || [];
  if (actions.some((a) => a?.action === 'file_bookmarks' && a.result === 'ok')) {
    const data = actions.find((a) => a?.action === 'file_bookmarks').data;
    if (Array.isArray(data?.bookmarks)) { userBookmarks = data.bookmarks; renderPlaces(); }
    else void loadBookmarks();
  }
  // Bookmarks change the sidebar only; everything else opens what it touched.
  const fileActions = actions.filter((a) => /^file_/.test(a?.action || '') && a.action !== 'file_bookmarks');
  if (!fileActions.length) return;

  window.dispatchEvent(new CustomEvent('plugin:focus', { detail: { name: FILES_PLUGIN } }));

  const deleted = fileActions.some((a) => a.action === 'file_delete' && a.result === 'ok');
  const touched = fileActions
    .map((a) => a.data?.path || a.data?.to || a.data?.trashed || a.data?.restored)
    .find((p) => typeof p === 'string' && p);
  const isDirAction = fileActions.some((a) => a.action === 'file_mkdir' && a.result === 'ok');

  void (async () => {
    if (deleted) { selection.clear(); await refresh(); return; }
    if (touched) {
      const dir = isDirAction ? touched : parentOf(touched);
      await navigate(dir, { push: true });
      const found = allEntries.find((en) => en.path === touched);
      if (found && !isDirAction) selectEntry(found, {});
      return;
    }
    await refresh();
  })();
}

/** A file asked for while the window was not mounted yet (see revealFile). */
let pendingReveal = null;
let pendingRevealDir = false;

/**
 * Show one file: open its folder, select it and quick-look it. Files is the
 * opener of last resort — the launcher hands it recent files no other app
 * owns (video, text, audio…) through the same `files:open` path the apps use.
 */
async function revealFile({ path, dir }) {
  if (!path) return;
  // A folder (from the launcher's search) opens in place.
  if (dir) {
    if (!mounted) { pendingReveal = path; pendingRevealDir = true; return; }
    await navigate(path);
    return;
  }
  if (!mounted) { pendingReveal = path; pendingRevealDir = false; return; }
  await navigate(parentOf(path));
  const entry = allEntries.find((en) => en.path === path);
  if (!entry || !mounted) return;
  selection.clear();
  selection.add(entry.path);
  lastAnchor = entry.path;
  syncSelectionDom();
  updateStatus();
  contentEl?.querySelector(`.files-entry[data-path="${cssEscape(entry.path)}"]`)?.scrollIntoView({ block: 'nearest' });
  void openPreview(entry);
}

let wired = false;
export function wireFilesEvents() {
  if (wired) return;
  wired = true;
  onOpenFromFiles(FILES_PLUGIN, revealFile);
  window.addEventListener('agent:actions', onAgentActions);
  window.addEventListener('keydown', onKeyDown);
  window.addEventListener('app:notification-action', (e) => {
    if (e.detail?.action === 'restore') void navigate('.Trash');
  });
  // hud.js polls the drive list for the whole session and shares it.
  window.addEventListener('files:volumes', (e) => applyVolumes(e.detail));
  // Other apps "reveal" saved files here (web/js/files.js).
  window.addEventListener('plugin:focus', (e) => {
    if (e.detail?.name !== FILES_PLUGIN) return;
    const { path, reveal } = e.detail;
    if (typeof reveal === 'string' && reveal) {
      if (!mounted) return; // the mount takes it from __pendingPluginFocus
      if (window.__pendingPluginFocus?.name === FILES_PLUGIN) window.__pendingPluginFocus = null;
      void revealFile({ path: reveal, dir: false });
      return;
    }
    if (typeof path !== 'string' || path === '') return;
    if (window.__pendingPluginFocus?.name === FILES_PLUGIN) window.__pendingPluginFocus = null;
    void navigate(path, { push: true });
  });
  // A peer plugin saved a file — refresh if it landed in the open folder.
  window.addEventListener('files:changed', (e) => {
    if (!mounted) return;
    const dir = e.detail?.dir ?? '';
    if (cwd === dir || cwd === '' || isRecent(cwd)) void refresh();
  });
  // An embedded app (Craft suite) wrote a file itself: the shell reports the
  // absolute path, so the folder on screen may be the one it landed in.
  window.addEventListener('files:external', () => {
    if (mounted) void refresh();
  });
}

/** The archive and bookmark items of the entry menu (not in the Trash). */
function archiveMenuItems(entry, targets) {
  const items = [];
  if (entry && entry.kind !== 'dir' && isArchiveName(entry.name)) {
    items.push({ type: 'item', label: t('plugin.files.archive.extract', null, 'Extract here'), icon: 'ui/archive', onClick: () => void extractEntry(entry) });
    items.push({ type: 'item', label: t('plugin.files.archive.contents', null, 'Show contents'), icon: 'ui/eye', onClick: () => void openPreview(entry) });
  }
  if (targets.length) {
    items.push({
      type: 'submenu',
      label: t('plugin.files.archive.compress', null, 'Compress'),
      icon: 'ui/compress',
      items: ARCHIVE_FORMATS.map((f) => ({ type: 'item', label: f.label, onClick: () => void compressEntries(targets, f.format) })),
    });
  }
  const folder = entry?.kind === 'dir' ? entry.path : (!entry ? cwd : null);
  if (folder != null && canBookmark(folder)) {
    items.push({ type: 'item', label: t('plugin.files.bookmark.add', null, 'Add to sidebar'), icon: 'ui/pin', checked: isBookmarked(folder), onClick: () => void toggleBookmark(folder) });
  }
  if (items.length) items.push({ type: 'separator' });
  return items;
}

/** Entries core splices into this window's right-click menu (PLUGINS.md §19). */
export function filesContextMenu(ctx) {
  const target = ctx?.target?.closest?.('.files-entry');
  const rel = target?.dataset?.path || (selection.size === 1 ? [...selection][0] : null);
  const entry = allEntries.find((en) => en.path === rel) || null;
  const trashed = isTrashPath(rel || cwd);
  const selected = selectionEntries();
  // Right-clicking an unselected entry acts on that entry (GNOME behaviour).
  const targets = entry && !selection.has(entry.path) ? [entry] : selected;
  const items = [];

  if (entry) {
    items.push({ type: 'item', label: t('plugin.files.ctx.open', null, 'Open'), icon: 'ui/expand', onClick: () => openEntry(entry) });
    if (entry.kind === 'file') items.push({ type: 'item', label: t('plugin.files.ctx.download', null, 'Download'), icon: 'ui/download', onClick: () => downloadEntry(entry) });
  }
  items.push({ type: 'item', label: t('plugin.files.menu.newFolder', null, 'New folder'), icon: 'ui/folder-plus', onClick: () => void newFolder() });
  items.push({ type: 'item', label: t('plugin.files.menu.uploadFiles', null, 'Upload files…'), icon: 'ui/upload', onClick: pickUpload });
  // A long press on an entry starts selecting from that entry.
  items.push(selectMode
    ? { type: 'item', label: t('plugin.files.toolbar.done', null, 'Done'), icon: 'ui/check', onClick: () => setSelectMode(false) }
    : { type: 'item', label: t('plugin.files.menu.select', null, 'Select'), icon: 'ui/select-all', onClick: () => { setSelectMode(true); if (entry) { selection.add(entry.path); syncSelectionDom(); updateStatus(); } } });
  items.push({ type: 'separator' });
  if (trashed) {
    items.push({ type: 'item', label: t('plugin.files.ctx.restore', null, 'Restore'), icon: 'ui/refresh', disabled: !targets.length, onClick: () => void restoreEntries(targets) });
    items.push({ type: 'item', label: t('plugin.files.ctx.deletePermanently', null, 'Delete permanently'), icon: 'ui/trash', danger: true, disabled: !targets.length, onClick: () => void removeEntries(targets, true) });
  } else if (isVolumePath(rel || cwd)) {
    items.push(...archiveMenuItems(entry, targets));
    items.push({ type: 'item', label: t('plugin.files.ctx.rename', null, 'Rename…'), icon: 'ui/pencil', disabled: targets.length !== 1, onClick: () => targets.length === 1 && void renameEntry(targets[0]) });
    items.push({ type: 'item', label: t('plugin.files.ctx.deletePermanently', null, 'Delete permanently'), icon: 'ui/trash', danger: true, disabled: !targets.length, onClick: () => void removeEntries(targets, true) });
  } else {
    items.push(...archiveMenuItems(entry, targets));
    items.push({ type: 'item', label: t('plugin.files.ctx.shareLink', null, 'Share link…'), icon: 'ui/link', disabled: targets.length !== 1, onClick: () => targets.length === 1 && void openShareDialog(targets[0]) });
    items.push({ type: 'item', label: t('plugin.files.ctx.rename', null, 'Rename…'), icon: 'ui/pencil', disabled: targets.length !== 1, onClick: () => targets.length === 1 && void renameEntry(targets[0]) });
    items.push({ type: 'item', label: t('plugin.files.ctx.moveToTrash', null, 'Move to Trash'), icon: 'ui/trash', danger: true, disabled: !targets.length, onClick: () => void removeEntries(targets, false) });
  }
  items.push({ type: 'separator' });
  items.push({ type: 'item', label: t('plugin.files.menu.showHidden', null, 'Show hidden files'), icon: 'ui/eye', checked: showHidden, onClick: toggleHidden });
  if (isTrashPath(cwd)) {
    items.push({ type: 'separator' });
    items.push({ type: 'item', label: t('plugin.files.menu.emptyTrash', null, 'Empty Trash'), icon: 'ui/warning', danger: true, onClick: () => void emptyTrash() });
  }
  return items;
}

export default {
  name: 'files',
  icon: 'ui/folder',
  mount: mountFilesTile,
  unmount: unmountFilesTile,
  getElement: getFilesTileElement,
  wireEvents: wireFilesEvents,
  contextMenu: filesContextMenu,
};
