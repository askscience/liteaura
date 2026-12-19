/**
 * hudWindowMenu.js — the focused window's menu in a split top bar.
 *
 * With `bar_position: 'split'` the apps move to the bottom dock and the top
 * bar keeps the clock and the status chips, which leaves its start free. That
 * room shows the focused window: its icon and name, and on click a menu of
 * what the window can do, read from the window itself:
 *
 *   - its sections: the view switch (`.ui-segmented`) or the tabs of a
 *     tab strip in its window bar, the current one checked;
 *   - its search, when the bar has one (the row focuses it);
 *   - its actions: every labelled button of its window bar, including the
 *     ones a narrow window folded into the "More" menu (ui/compact.js);
 *   - the window itself: full screen and close.
 *
 * Settings → Appearance → "Window menu" picks how it looks (`window_menu`,
 * preferences.js): `off`; `single`, the one item above; or `menubar`, a row
 * of menus as on a Mac: the window's name (search, full screen, close), its
 * sections, then each action of its window bar. An action that opens a menu
 * of its own opens it under the row (contextMenu.js `anchorNextMenu`). The
 * actions that do not fit go into a last "More" menu.
 *
 * A layer that covers the window (Photos' viewer and editor) marks its bar
 * `data-window-menu-source`; while it is on screen, the menu reads that bar.
 *
 * Nothing is copied or declared twice: a row is a click on the window's own
 * control, so a plugin gets the menu by having a window bar, and the bar stays
 * the place where its tools live. The menu is read when it opens, so it is
 * always the window's current state. Phones (no split bar) and the capsule
 * style (a compact pill by design) leave it out (css/barStyles.css).
 */

import { createMenu } from './menuFactory.js';
import { el, menuLabel, menuPopup, menuRow } from './hudMenuShared.js';
import { anchorNextMenu } from './contextMenu.js';
import { closeWindow, getFocus, getFullscreen, toggleFullscreen } from './desktop.js';
import { coreWindowTitle, isCoreWindow } from './coreWindows.js';
import { pluginIconEl } from './pluginIcon.js';
import { controlButton, icon, rescopeIcons } from '../ui/index.js';
import { t } from './i18n.js';
import { pluginName } from './pluginName.js';

let group = null;
let trigger = null;
let iconSlot = null;
let labelEl = null;
let body = null;
/** The window the trigger shows, `null` when none is focused. */
let current = null;
let syncQueued = false;
/** The menubar row (`menubar` mode) and what it was last built from. */
let rowEl = null;
let rowSignature = '';
let barObserver = null;
let observedBar = null;
/** The actions folded into "More" because the row had no room for them. */
let overflow = [];
let sectionsBody = null;
let moreBody = null;

function windowMenuMode() {
  const mode = document.documentElement.dataset.windowMenu;
  return mode === 'off' || mode === 'menubar' ? mode : 'single';
}

const sectionsMenu = createMenu({
  build: () => {
    const { popup, body: b } = menuPopup('window-menu', t('hud.windowSections', null, 'Sections'));
    popup.setAttribute('role', 'menu');
    sectionsBody = b;
    popup.appendChild(b);
    return popup;
  },
  align: 'left',
  onOpen: () => renderSections(),
});

const moreMenu = createMenu({
  build: () => {
    const { popup, body: b } = menuPopup('window-menu', t('common.more', null, 'More'));
    popup.setAttribute('role', 'menu');
    moreBody = b;
    popup.appendChild(b);
    return popup;
  },
  align: 'left',
  onOpen: () => renderMore(),
});

const menu = createMenu({
  build: buildPopup,
  align: 'left',
  minHeight: 160,
  onOpen: () => render(),
});

function windowTitle(name) {
  if (isCoreWindow(name)) return coreWindowTitle(name);
  return pluginName(name);
}

function tileFor(name) {
  if (!name) return null;
  const esc = typeof CSS !== 'undefined' && CSS.escape ? CSS.escape(name) : name;
  return document.querySelector(`#tile-grid .tile[data-plugin="${esc}"]`);
}

/** The window that has the focus and is on screen. */
function focusedWindow() {
  const marked = document.querySelector('#tile-grid .tile.tile--focused');
  const name = marked?.dataset.plugin || getFocus();
  const tile = tileFor(name);
  if (!tile || tile.hidden || tile.classList.contains('hidden') || !tile.getClientRects().length) return null;
  return name;
}

/* ── Reading the window bar ────────────────────────────────── */

/** Hidden inside `root`: the element or a box between it and the root. */
function hiddenWithin(node, root) {
  for (let n = node; n && n !== root; n = n.parentElement) {
    if (n.hidden || n.classList?.contains('hidden')) return true;
  }
  return false;
}

function labelOf(btn) {
  const own = btn.getAttribute('aria-label') || btn.title;
  if (own) return own.trim();
  return [...btn.childNodes]
    .filter((n) => !(n.classList?.contains('ui-icon') || n.classList?.contains('ui-spinner')))
    .map((n) => n.textContent.trim()).filter(Boolean).join(' ');
}

function isOn(node) {
  return ['aria-pressed', 'aria-checked', 'aria-selected'].some((a) => node.getAttribute(a) === 'true')
    || node.classList.contains('is-active') || node.classList.contains('is-selected');
}

/**
 * Sections, search and actions of a window bar, in bar order. Folded
 * actions sit in the bar's "More" list, after the ones still in the bar —
 * which is where they stood before folding.
 */
function readBar(bar) {
  const sections = [];
  const actions = [];
  let search = null;
  const roots = [bar];
  const folded = bar.__compact?.overflowList?.();
  if (folded) roots.push(folded);
  for (const root of roots) {
    for (const node of root.querySelectorAll('button, input')) {
      if (hiddenWithin(node, root)) continue;
      if (node.tagName === 'INPUT') {
        if (!search && (node.type === 'search' || node.closest('.ui-search'))) search = node;
        continue;
      }
      if (node.classList.contains('ui-overflow-btn') || node.closest('.ui-search, .ui-select-wrap')) continue;
      const tab = node.closest('.ui-tab');
      if (tab) {
        if (node.classList.contains('ui-tab-label')) {
          sections.push({ node, label: labelOf(node) || tab.textContent.trim(), on: isOn(tab) });
        }
        continue;
      }
      const label = labelOf(node);
      if (!label) continue;
      const entry = { node, label, on: isOn(node), disabled: node.disabled || node.getAttribute('aria-disabled') === 'true' };
      (node.closest('.ui-segmented') ? sections : actions).push(entry);
    }
  }
  return { sections, actions, search };
}

/**
 * The bar the window shows now: a layer that covers the window (a viewer, an
 * editor) marks its own bar `data-window-menu-source`, and while it is on
 * screen its tools are the window's; otherwise the window bar.
 */
function activeBar(tile) {
  if (!tile) return null;
  for (const bar of tile.querySelectorAll('[data-window-menu-source]')) {
    if (bar.getClientRects().length) return bar;
  }
  return tile.querySelector('[data-window-bar]');
}

/** The control's own icon, so the row looks like the button it presses. */
function leadFor(node) {
  const glyph = node.querySelector('.ui-icon');
  if (glyph) {
    const copy = rescopeIcons(glyph.cloneNode(true));
    copy.classList.add('hud-menu-icon');
    return copy;
  }
  return el('span', 'hud-menu-icon hud-window-menu-blank');
}

/** Close first, then press: a control that opens its own menu opens it on a
 *  clear screen, anchored to itself in the window. */
function press(run) {
  menu.close();
  sectionsMenu.close();
  moreMenu.close();
  requestAnimationFrame(run);
}

/* ── The popup ─────────────────────────────────────────────── */

function buildPopup() {
  const { popup, body: b } = menuPopup('window-menu', t('hud.windowMenu', null, 'Window menu'));
  popup.setAttribute('role', 'menu');
  body = b;
  popup.appendChild(body);
  return popup;
}

function section(title, rows) {
  const wrap = el('div', 'hud-menu-section');
  if (title) wrap.appendChild(menuLabel(title));
  const list = el('div', 'hud-menu-list');
  for (const row of rows) list.appendChild(row);
  wrap.appendChild(list);
  return wrap;
}

function render() {
  if (!body) return;
  body.replaceChildren();
  const name = focusedWindow();
  if (!name) { menu.close(); return; }
  const bar = activeBar(tileFor(name));
  const read = bar ? readBar(bar) : { sections: [], actions: [], search: null };
  const { search } = read;
  // The menubar shows sections and actions in the row: the name's menu keeps
  // the search and the window itself.
  const menubar = windowMenuMode() === 'menubar';
  const sections = menubar ? [] : read.sections;
  const actions = menubar ? [] : read.actions;

  if (sections.length) {
    body.appendChild(section(t('hud.windowSections', null, 'Sections'), sections.map((s) => menuRow({
      leading: leadFor(s.node),
      title: s.label,
      selected: s.on,
      role: 'menuitemradio',
      onClick: () => press(() => s.node.click()),
    }))));
  }

  const tools = [];
  if (search) {
    tools.push(menuRow({
      iconName: 'ui/search',
      title: t('common.search', null, 'Search…'),
      role: 'menuitem',
      onClick: () => press(() => { search.focus(); search.select?.(); }),
    }));
  }
  for (const a of actions) {
    tools.push(menuRow({
      leading: leadFor(a.node),
      title: a.label,
      selected: a.on,
      disabled: a.disabled,
      role: 'menuitem',
      onClick: () => press(() => a.node.click()),
    }));
  }
  if (tools.length) body.appendChild(section(null, tools));

  const full = getFullscreen() === name;
  body.appendChild(section(t('hud.windowGroup', null, 'Window'), [
    menuRow({
      iconName: 'ui/expand',
      title: full
        ? t('touchbar.exitFullscreen', null, 'Exit full screen')
        : t('touchbar.fullscreen', null, 'Full screen'),
      selected: full,
      role: 'menuitem',
      onClick: () => press(() => toggleFullscreen(name)),
    }),
    menuRow({
      iconName: 'ui/close',
      title: t('touchbar.closeWindow', null, 'Close window'),
      role: 'menuitem',
      onClick: () => press(() => closeWindow(name)),
    }),
  ]));
  requestAnimationFrame(() => menu.reposition());
}

function sectionRows(sections) {
  return sections.map((s) => menuRow({
    leading: leadFor(s.node),
    title: s.label,
    selected: s.on,
    role: 'menuitemradio',
    onClick: () => press(() => s.node.click()),
  }));
}

function actionRows(actions) {
  return actions.map((a) => menuRow({
    leading: leadFor(a.node),
    title: a.label,
    selected: a.on,
    disabled: a.disabled,
    role: 'menuitem',
    onClick: () => press(() => a.node.click()),
  }));
}

function renderSections() {
  if (!sectionsBody) return;
  const bar = activeBar(tileFor(focusedWindow()));
  const { sections } = bar ? readBar(bar) : { sections: [] };
  if (!sections.length) { sectionsMenu.close(); return; }
  sectionsBody.replaceChildren(section(null, sectionRows(sections)));
  requestAnimationFrame(() => sectionsMenu.reposition());
}

function renderMore() {
  if (!moreBody) return;
  if (!overflow.length) { moreMenu.close(); return; }
  moreBody.replaceChildren(section(null, actionRows(overflow)));
  requestAnimationFrame(() => moreMenu.reposition());
}

/* ── The menubar row ───────────────────────────────────────── */

function rowItem(label, { popup = false, on = false, disabled = false } = {}) {
  const btn = controlButton();
  btn.type = 'button';
  btn.className = 'ui-hud-menu-trigger hud-window-menubar-item';
  if (on) btn.classList.add('is-on');
  btn.disabled = disabled;
  btn.setAttribute('role', 'menuitem');
  const text = el('span', 'ui-hud-menu-label', label);
  btn.appendChild(text);
  if (popup) btn.setAttribute('aria-haspopup', 'menu');
  return btn;
}

/** Press a window control from the row: a menu it opens comes up under the
 *  row's item instead of beside the window's own button. */
function pressFromRow(item, node) {
  anchorNextMenu(item.getBoundingClientRect());
  press(() => node.click());
}

/** Rebuild the row when what the window offers changed. */
function syncRow(name) {
  if (!rowEl) return;
  const bar = name ? activeBar(tileFor(name)) : null;
  observeBar(bar);
  const { sections, actions } = bar ? readBar(bar) : { sections: [], actions: [] };
  const signature = JSON.stringify([
    name,
    sections.map((s) => s.label),
    actions.map((a) => [a.label, a.on, a.disabled]),
  ]);
  if (signature === rowSignature) return;
  rowSignature = signature;
  sectionsMenu.close();
  moreMenu.close();
  const items = [];
  if (sections.length) {
    const item = rowItem(t('hud.windowSections', null, 'Sections'), { popup: true });
    item.addEventListener('click', () => sectionsMenu.toggle(item));
    items.push(item);
  }
  for (const a of actions) {
    const item = rowItem(a.label, { on: a.on, disabled: a.disabled });
    item.addEventListener('click', () => pressFromRow(item, a.node));
    item.__action = a;
    items.push(item);
  }
  const more = rowItem(t('common.more', null, 'More'), { popup: true });
  more.classList.add('hud-window-menubar-more');
  more.addEventListener('click', () => moreMenu.toggle(more));
  rowEl.replaceChildren(...items, more);
  requestAnimationFrame(fitRow);
}

/** Fold the actions that do not fit into "More", from the end. */
function fitRow() {
  if (!rowEl) return;
  const more = rowEl.querySelector('.hud-window-menubar-more');
  if (!more) return; // the row was emptied before this frame ran
  const items = [...rowEl.children].filter((n) => n !== more);
  for (const item of items) item.hidden = false;
  more.hidden = true;
  overflow = [];
  if (rowEl.scrollWidth <= rowEl.clientWidth + 1) return;
  more.hidden = false;
  for (let i = items.length - 1; i >= 0 && rowEl.scrollWidth > rowEl.clientWidth + 1; i -= 1) {
    if (!items[i].__action) continue; // the sections menu stays in the row
    items[i].hidden = true;
    overflow.unshift(items[i].__action);
  }
  if (!overflow.length) more.hidden = true;
}

/** Follow the window bar while it is in the row: a toggled, hidden or
 *  disabled control shows in the row at once. */
function observeBar(bar) {
  if (bar === observedBar) return;
  barObserver?.disconnect();
  observedBar = bar;
  if (!bar || typeof MutationObserver === 'undefined') return;
  barObserver ??= new MutationObserver(schedule);
  barObserver.observe(bar, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: ['hidden', 'disabled', 'aria-pressed', 'aria-checked', 'aria-selected', 'aria-disabled', 'class', 'title', 'aria-label'],
  });
}

function clearRow() {
  if (!rowEl) return;
  observeBar(null);
  rowSignature = '';
  overflow = [];
  rowEl.replaceChildren();
  sectionsMenu.close();
  moreMenu.close();
}

/* ── The trigger ───────────────────────────────────────────── */

function sync() {
  syncQueued = false;
  if (!trigger) return;
  const split = document.documentElement.dataset.barPos === 'split';
  const mode = windowMenuMode();
  const name = split && mode !== 'off' ? focusedWindow() : null;
  group.hidden = !name;
  if (!name) {
    current = null;
    menu.close();
    clearRow();
    return;
  }
  if (mode === 'menubar') syncRow(name);
  else clearRow();
  const title = windowTitle(name);
  if (name !== current) {
    current = name;
    iconSlot.replaceChildren(pluginIconEl(name, { size: 16, fallback: 'ui/puzzle' }));
    menu.close();
  }
  labelEl.textContent = title;
  trigger.setAttribute('aria-label', `${title}: ${t('hud.windowMenu', null, 'Window menu')}`);
}

function schedule() {
  if (syncQueued) return;
  syncQueued = true;
  requestAnimationFrame(sync);
}

export function initHudWindowMenu() {
  if (group) return;
  const time = document.querySelector('#hud-header .hud-group--time');
  if (!time) return;
  group = el('div', 'hud-group hud-group--window');
  group.hidden = true;
  trigger = controlButton();
  trigger.type = 'button';
  trigger.id = 'hud-window-menu';
  trigger.className = 'ui-hud-menu-trigger hud-window-menu-trigger';
  trigger.setAttribute('aria-haspopup', 'menu');
  trigger.setAttribute('aria-expanded', 'false');
  iconSlot = el('span', 'hud-window-menu-icon');
  iconSlot.setAttribute('aria-hidden', 'true');
  labelEl = el('span', 'ui-hud-menu-label');
  const chevron = el('span', 'ui-hud-menu-chevron');
  chevron.appendChild(icon('ui/chevron-down', { size: 13 }));
  trigger.append(iconSlot, labelEl, chevron);
  trigger.addEventListener('click', () => menu.toggle(trigger));
  rowEl = el('div', 'hud-window-menubar');
  rowEl.setAttribute('role', 'menubar');
  group.append(trigger, rowEl);
  time.after(group);
  window.addEventListener('resize', () => requestAnimationFrame(fitRow));

  for (const name of ['desktop:changed', 'windows:changed', 'window:active', 'plugins:changed', 'desktop:immersive', 'locale:change']) {
    window.addEventListener(name, schedule);
  }
  // Raising a floating window by clicking it moves the focus without a
  // desktop event (desktop/layout.js raiseWindow).
  document.getElementById('tile-grid')?.addEventListener('pointerdown', schedule, true);
  schedule();
}
