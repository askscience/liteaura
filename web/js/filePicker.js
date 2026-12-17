/**
 * filePicker.js — the shell's own file dialog.
 *
 * The shell's pickers and the Craft web apps use a classic `<input type=file>`.
 * In the kiosk the web engine has no file-dialog handler, so clicking Open did
 * nothing. This module is the shell side of the answer: it browses the user's
 * home through the Files plugin (`/api/files/home`, `/api/files/list`,
 * `/api/files/raw`) and returns the picked entries — or real `File` objects for
 * code that wants bytes.
 *
 * It is app-agnostic: the plugin upload, the wallpaper picker and every web-app
 * `<input type=file>` (through the shim in `webAppSurface.js`) use the same
 * dialog, and every Craft app installed later gets it for free.
 */

import { apiFetch, isRemoteSession } from './api.js';
import { floating, button, iconButton, icon, emptyState, toast } from '../ui/index.js';
import { t } from './i18n.js';

/** The Files plugin serves inline files up to this size; bigger reads use ranges. */
const MAX_PICK_BYTES = 256 * 1024 * 1024;

/** Cached answer to "can the shell offer its picker?" */
let available;

/**
 * Turn an `<input accept>` value into a predicate over Files entries.
 * Extensions (`.docx`), wildcard types (`image/*`) and common exact types are
 * understood; an unknown rule keeps the file rather than hiding something the
 * app may accept.
 */
export function acceptMatcher(accept) {
  const rules = String(accept ?? '')
    .split(',')
    .map((rule) => rule.trim().toLowerCase())
    .filter(Boolean);
  if (!rules.length) return () => true;
  return (entry) => {
    if (!entry || entry.kind === 'dir') return true;
    const ext = String(entry.ext ?? '').toLowerCase();
    const mime = String(entry.mime ?? '').toLowerCase();
    return rules.some((rule) => {
      if (rule.startsWith('.')) return rule.slice(1) === ext;
      if (rule.endsWith('/*')) {
        if (rule === 'image/*') return !!entry.is_image || mime.startsWith('image/');
        if (rule === 'audio/*') return !!entry.is_audio || mime.startsWith('audio/');
        if (rule === 'video/*') return !!entry.is_video || mime.startsWith('video/');
        if (rule === 'text/*') return !!entry.is_text || mime.startsWith('text/');
        return true;
      }
      if (rule === 'application/pdf') return !!entry.is_pdf || ext === 'pdf';
      if (rule === 'application/zip') return !!entry.is_archive || ext === 'zip';
      if (rule === 'text/plain') return !!entry.is_text || ext === 'txt';
      return true;
    });
  };
}

/** Raw bytes of one home-relative file (the Files plugin's own read route). */
export async function readFileBytes(path) {
  return apiFetch(`/api/files/raw?path=${encodeURIComponent(path)}`, { responseType: 'blob' });
}

/**
 * Turn picked entries into `File` objects **of the given realm**. A web app's
 * `File`/`DataTransfer` classes belong to its own window, so the shim builds
 * them there (`realm.File`) — mixing realms makes some engines reject the
 * assignment to `input.files`.
 */
export async function filesFromEntries(realm, entries) {
  const files = [];
  for (const entry of entries) {
    const blob = await readFileBytes(entry.path);
    files.push(new realm.File([blob], entry.name, { type: blob?.type || '' }));
  }
  return files;
}

/** Is the Files plugin answering? One probe per session. */
export async function pickerAvailable() {
  if (available) return true;
  // Only a yes is remembered: a probe made before sign-in (or before the Files
  // plugin was installed) must not hide the picker for the rest of the session.
  try {
    await apiFetch('/api/files/home');
    available = true;
  } catch {
    available = false;
  }
  return available;
}

/** The Files window's own icon mapping, so a file looks the same in both. */
function entryIcon(entry) {
  if (entry.kind === 'dir') return 'ui/folder';
  if (entry.is_image) return 'ui/image';
  if (entry.is_pdf) return 'ui/doc';
  if (entry.is_video) return 'ui/video';
  if (entry.is_audio) return 'ui/music';
  if (entry.is_archive) return 'ui/archive';
  return 'ui/file';
}

/** The coloured folder artwork the Files window uses for the home folders. */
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

/** A live thumbnail for images, the Files artwork for everything else. */
function thumbFor(entry) {
  const thumb = document.createElement('span');
  thumb.className = 'file-picker-thumb';
  const glyph = (name) => {
    thumb.classList.add('is-glyph');
    thumb.appendChild(icon(name, { size: 30 }));
  };
  if (entry.kind === 'dir') {
    thumb.classList.add('is-folder');
    glyph(folderIconFor(entry.name));
    return thumb;
  }
  if (entry.is_image || entry.is_video) {
    const img = document.createElement('img');
    img.className = 'file-picker-img';
    img.alt = '';
    img.loading = 'lazy';
    img.decoding = 'async';
    img.addEventListener('error', () => {
      if (entry.is_image && !img.dataset.fallback) {
        img.dataset.fallback = '1';
        img.src = `/api/files/raw?path=${encodeURIComponent(entry.path)}`;
        return;
      }
      img.remove();
      glyph(entryIcon(entry));
    });
    img.src = entry.is_video
      ? `/api/files/video-frame?path=${encodeURIComponent(entry.path)}&t=1&size=320`
      : `/api/files/thumb?path=${encodeURIComponent(entry.path)}&size=320`;
    thumb.appendChild(img);
    if (entry.is_video) {
      const play = document.createElement('span');
      play.className = 'file-picker-play';
      play.appendChild(icon('ui/play', { size: 12 }));
      thumb.appendChild(play);
    }
    return thumb;
  }
  glyph(entryIcon(entry));
  const ext = String(entry.ext || '').toUpperCase();
  if (ext && ext.length <= 5) {
    const badge = document.createElement('span');
    badge.className = 'file-picker-ext';
    badge.textContent = ext;
    thumb.appendChild(badge);
  }
  return thumb;
}

/**
 * One grid cell: click picks a file / opens a folder, double-click or Enter
 * opens the file. The name gets two lines and then an ellipsis, so a long
 * name never runs into the next row.
 */
function entryCell(entry, { onPick, onOpen }) {
  const cell = document.createElement('button');
  cell.type = 'button';
  cell.className = 'file-picker-entry';
  cell.dataset.path = entry.path;
  cell.dataset.kind = entry.kind === 'dir' ? 'dir' : 'file';
  cell.title = entry.name;
  const name = document.createElement('span');
  name.className = 'file-picker-name';
  name.textContent = entry.name;
  const check = document.createElement('span');
  check.className = 'file-picker-check';
  check.appendChild(icon('ui/check', { size: 12 }));
  cell.append(thumbFor(entry), name, check);
  cell.addEventListener('click', (event) => {
    if (entry.kind === 'dir') onOpen(entry);
    else if (event.detail === 2) onOpen(entry);
    else onPick(entry);
  });
  cell.addEventListener('keydown', (event) => {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    if (entry.kind === 'dir') onOpen(entry);
    else {
      onPick(entry);
      onOpen(entry);
    }
  });
  return cell;
}

/** Folders first, then files, each by name (the server order is not promised). */
function byKindThenName(a, b) {
  const da = a.kind === 'dir' ? 0 : 1;
  const db = b.kind === 'dir' ? 0 : 1;
  if (da !== db) return da - db;
  return String(a.name).localeCompare(String(b.name), undefined, { numeric: true, sensitivity: 'base' });
}

/**
 * The picker window. Resolves the chosen entries (`{name, path, kind, ext,
 * size}`), an empty array on Cancel, and `null` when the Files plugin is not
 * available (callers then keep their old behavior).
 *
 * Desktop: a floating window. Phone: a bottom sheet (css/plugins.css). The
 * wearable face: a full-screen round panel whose content stays inside the
 * inscribed circle.
 *
 * `folder: true` picks a folder instead: only folders are listed, a click
 * opens one, and the main button takes the folder on view (resolving
 * `[{ name, path, kind: 'dir' }]`, `path` relative to the home, `''` for the
 * home itself).
 */
export async function pickPaths({ accept = '', multiple = false, folder = false } = {}) {
  if (!(await pickerAvailable())) return null;
  const matches = acceptMatcher(accept);

  return new Promise((resolve) => {
    let current = '';
    let home = '';
    let entries = [];
    let settled = false;
    const chosen = new Map();

    // Path bar: up, then the home and each folder as a crumb.
    const pathBar = document.createElement('div');
    pathBar.className = 'file-picker-path';
    const upBtn = iconButton({
      icon: 'ui/arrow-up',
      label: t('files.pickerUp', null, 'Up one folder'),
      size: 'sm',
      variant: 'quiet',
    });
    upBtn.classList.add('file-picker-up');
    const crumbs = document.createElement('nav');
    crumbs.className = 'file-picker-crumbs';
    pathBar.append(upBtn, crumbs);

    const gridHost = document.createElement('div');
    gridHost.className = 'file-picker-grid';
    const cells = new Map();

    const footer = document.createElement('div');
    footer.className = 'file-picker-actions';
    const summary = document.createElement('span');
    summary.className = 'file-picker-summary';
    const cancelBtn = button({
      label: t('files.pickerCancel', null, 'Cancel'),
      icon: 'ui/close',
      variant: 'ghost',
      size: 'sm',
    });
    cancelBtn.classList.add('file-picker-cancel');
    const openBtn = button({
      label: folder ? t('files.pickerUseFolder', null, 'Use this folder') : t('files.pickerOpen', null, 'Open'),
      icon: 'ui/check',
      variant: 'primary',
      size: 'sm',
      disabled: !folder,
    });
    openBtn.classList.add('file-picker-open');
    footer.append(summary, cancelBtn, openBtn);

    const title = folder ? t('files.pickerFolderTitle', null, 'Choose a folder') : t('files.pickerTitle', null, 'Open a file');
    const dialog = floating({
      key: 'file-picker',
      title,
      label: title,
      wide: true,
      body: [pathBar, gridHost, footer],
      removeOnClose: true,
      onClose: () => finish([]),
    });
    dialog.el.classList.add('file-picker');

    function finish(result) {
      if (settled) return;
      settled = true;
      resolve(result);
    }

    function close(result) {
      finish(result);
      dialog.close();
    }

    cancelBtn.addEventListener('click', () => close([]));
    openBtn.addEventListener('click', () => {
      if (folder) {
        const name = current ? current.split('/').pop() : (String(home || '~').split('/').filter(Boolean).pop() || '~');
        close([{ name, path: current, kind: 'dir' }]);
        return;
      }
      close([...chosen.values()]);
    });
    upBtn.addEventListener('click', () => {
      if (!current) return;
      void load(current.includes('/') ? current.replace(/\/[^/]+$/, '') : '');
    });

    function crumb(label, path, isCurrent, iconName = null) {
      const el = document.createElement(isCurrent ? 'span' : 'button');
      el.className = 'file-picker-crumb' + (isCurrent ? ' is-current' : '');
      if (!isCurrent) {
        el.type = 'button';
        el.addEventListener('click', () => void load(path));
      }
      if (iconName) el.appendChild(icon(iconName, { size: 14 }));
      const text = document.createElement('span');
      text.textContent = label;
      el.appendChild(text);
      el.title = label;
      return el;
    }

    function paintCrumbs() {
      crumbs.textContent = '';
      const homeName = String(home || '~').split('/').filter(Boolean).pop() || '~';
      crumbs.appendChild(crumb(homeName, '', !current, 'ui/home'));
      const parts = current ? current.split('/') : [];
      parts.forEach((part, i) => {
        const sep = document.createElement('span');
        sep.className = 'file-picker-sep';
        sep.appendChild(icon('ui/chevron-right', { size: 12 }));
        crumbs.appendChild(sep);
        crumbs.appendChild(crumb(part, parts.slice(0, i + 1).join('/'), i === parts.length - 1));
      });
      // The current folder is the end of the trail: keep it in view.
      crumbs.scrollLeft = crumbs.scrollWidth;
    }

    function refresh() {
      if (folder) {
        summary.textContent = current ? current.split('/').pop() : (String(home || '~').split('/').filter(Boolean).pop() || '~');
        summary.classList.remove('is-empty');
        openBtn.disabled = false;
        return;
      }
      const picked = [...chosen.values()];
      summary.textContent = picked.length === 1
        ? picked[0].name
        : picked.length
          ? t('files.pickerSelected', { count: picked.length }, `${picked.length} selected`)
          : t('files.pickerNoSelection', null, 'Nothing selected');
      summary.classList.toggle('is-empty', !picked.length);
      openBtn.disabled = chosen.size === 0;
      dialog.el.classList.toggle('has-selection', chosen.size > 0);
      for (const [path, cell] of cells) {
        const on = chosen.has(path);
        cell.classList.toggle('is-selected', on);
        cell.setAttribute('aria-pressed', String(on));
      }
    }

    function choose(entry) {
      if (!multiple) {
        const was = chosen.has(entry.path);
        chosen.clear();
        if (was) { refresh(); return; }
      } else if (chosen.has(entry.path)) {
        chosen.delete(entry.path);
        refresh();
        return;
      }
      if (entry.size > MAX_PICK_BYTES) {
        toast(t('files.pickerTooLarge', { name: entry.name }, `${entry.name} is too large to open`), {
          type: 'error',
        });
        refresh();
        return;
      }
      chosen.set(entry.path, entry);
      refresh();
    }

    function render() {
      gridHost.textContent = '';
      gridHost.scrollTop = 0;
      cells.clear();
      for (const entry of entries) {
        const cell = entryCell(entry, {
          onPick: choose,
          onOpen: (picked) => {
            if (picked.kind === 'dir') {
              void load(picked.path);
              return;
            }
            if (!chosen.has(picked.path)) choose(picked);
            if (chosen.size) close([...chosen.values()]);
          },
        });
        cells.set(entry.path, cell);
        gridHost.appendChild(cell);
      }
      if (!entries.length) {
        gridHost.appendChild(emptyState({
          icon: 'ui/folder',
          title: folder ? t('files.pickerNoFolders', null, 'No folders here') : t('files.pickerEmpty', null, 'No files here'),
        }));
      }
      refresh();
    }

    async function load(path) {
      dialog.el.classList.add('is-loading');
      try {
        const query = path ? `?path=${encodeURIComponent(path)}` : '';
        const response = await apiFetch(path ? `/api/files/list${query}` : '/api/files/home');
        const data = response?.data ?? {};
        current = data.path ?? '';
        if (data.home) home = data.home;
        entries = (data.entries ?? [])
          .filter((entry) => entry && entry.name && !entry.hidden && (entry.kind === 'dir' || (!folder && matches(entry))))
          .sort(byKindThenName);
        upBtn.disabled = !current;
        chosen.clear();
        paintCrumbs();
        render();
      } catch (error) {
        toast(error?.message || t('files.pickerUnavailable', null, 'Could not read this folder'), {
          type: 'error',
        });
      } finally {
        dialog.el.classList.remove('is-loading');
      }
    }

    dialog.open();
    void load('');
  });
}

/**
 * Pick files and hand back `File` objects (the shell's own callers: plugin
 * upload, wallpaper). `null` means the picker is unavailable — the caller keeps
 * its old `<input type=file>` path.
 */
/**
 * Pick a folder in the home. Resolves its home-relative path (`''` for the
 * home), `undefined` on Cancel, and `null` when the picker is unavailable.
 */
export async function pickFolder() {
  const picked = await pickPaths({ folder: true });
  if (picked === null) return null;
  return picked[0] ? picked[0].path : undefined;
}

export async function pickFilesFromShell({ accept = '', multiple = false } = {}) {
  // A remote screen uploads from its own device: the browser's picker.
  if (isRemoteSession()) return null;
  const picked = await pickPaths({ accept, multiple });
  if (picked === null) return null;
  try {
    return await filesFromEntries(globalThis, picked);
  } catch (error) {
    toast(error?.message || t('files.pickerUnavailable', null, 'Could not read this folder'), {
      type: 'error',
    });
    return [];
  }
}

/**
 * Point every `<input type=file>` of a window (the app's own, or a web app's
 * frame) at the shell's picker instead of the engine's dialog — in the kiosk
 * that dialog is a foreign Qt window, or nothing at all. The user picks through
 * the Files plugin, the bytes come back from it, and the input receives real
 * `File` objects with `input`/`change` dispatched — exactly what its code
 * listens for. App-agnostic: no surface needs code of its own.
 *
 * Both ways an input opens are covered: `input.click()` / `showPicker()` from
 * code, and a click on the input itself or on its `<label>` (the label
 * forwards a click to the input, so one capture listener catches both).
 * An input marked `data-native-picker` keeps the engine's dialog — the fallback
 * path used when the Files plugin is not answering.
 */
export function installFileInputShim(realm) {
  if (!realm || realm.__shinyFileInput) return;
  const proto = realm.HTMLInputElement?.prototype;
  if (!proto) return;
  realm.__shinyFileInput = true;

  const nativeClick = proto.click;
  const nativeShow = proto.showPicker;
  const isFileInput = (el) => el instanceof realm.HTMLInputElement
    && el.type === 'file' && !el.disabled && !el.hasAttribute?.('data-native-picker')
    // A remote screen keeps the browser's own dialog: its files are on that device.
    && !isRemoteSession();

  const fill = async (input) => {
    const picked = await pickPaths({ accept: input.accept || '', multiple: !!input.multiple });
    if (picked === null) {
      // No Files plugin: hand the input back to the engine's own dialog.
      input.setAttribute?.('data-native-picker', '');
      try {
        nativeClick.call(input);
      } finally {
        input.removeAttribute?.('data-native-picker');
      }
      return;
    }
    if (!picked.length) {
      input.dispatchEvent(new realm.Event('cancel', { bubbles: false }));
      return;
    }
    const files = await filesFromEntries(realm, picked);
    const transfer = new realm.DataTransfer();
    for (const file of files) transfer.items.add(file);
    input.files = transfer.files;
    input.dispatchEvent(new realm.Event('input', { bubbles: true }));
    input.dispatchEvent(new realm.Event('change', { bubbles: true }));
  };

  const intercept = (input) => {
    void fill(input).catch((error) => {
      console.warn('file picker failed', error);
    });
  };

  proto.click = function (...args) {
    if (isFileInput(this)) {
      intercept(this);
      return undefined;
    }
    return nativeClick.apply(this, args);
  };
  if (typeof nativeShow === 'function') {
    proto.showPicker = function (...args) {
      if (isFileInput(this)) {
        intercept(this);
        return undefined;
      }
      return nativeShow.apply(this, args);
    };
  }
  // A real click (on the input, or forwarded by its label): cancelling the
  // click event is what stops the engine's dialog.
  realm.document?.addEventListener('click', (event) => {
    const target = event.target;
    if (!isFileInput(target)) return;
    event.preventDefault();
    intercept(target);
  }, true);
}
