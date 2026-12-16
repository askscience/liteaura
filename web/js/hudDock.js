/**
 * hudDock.js — the lower half of a split top bar.
 *
 * With `bar_position: 'split'` (Settings → Appearance → Top bar position) the
 * bar is cut in two: the clock, the weather and the status chips stay in
 * `#hud-header` along the top edge, while the voice bar, the plugin tray and
 * the Plugins button move into `#hud-dock`, a pill centred on the bottom edge.
 *
 * The pieces are moved, not copied: every listener, menu and observer keeps
 * working on the same elements. A comment marker stays where each one lives in
 * the single bar, so any other position puts it back exactly there.
 * fullscreen.css draws the dock (position, autohide, fullscreen).
 */

/** What leaves the top bar for the dock, in the dock's order. */
const MOVED = ['#sphere-container', '.hud-group--apps', '#plugins-btn'];

let dock = null;
let rail = null;
const homes = new Map(); // element → the marker it returns to

function place(split) {
  for (const [el, marker] of homes) {
    if (split) {
      // The voice bar is the dock's first icon, inside the pill, and the tray
      // follows it; the Plugins button closes the tray's own group, so the
      // "isles" style draws them as one island.
      const apps = rail.querySelector('.hud-group--apps');
      if (el.id === 'sphere-container') {
        const tray = apps?.querySelector('#hud-plugins');
        if (tray && el.nextSibling !== tray) apps.insertBefore(el, tray);
        else if (!tray && el.parentElement !== rail) rail.prepend(el);
      } else if (el.id === 'plugins-btn' && apps) {
        if (el.parentElement !== apps) apps.appendChild(el);
      } else if (el.parentElement !== rail) {
        rail.appendChild(el);
      }
    } else if (marker.nextSibling !== el) {
      marker.after(el);
    }
  }
}

function sync() {
  place(document.documentElement.dataset.barPos === 'split');
}

export function initHudDock() {
  if (dock) return;
  dock = document.getElementById('hud-dock');
  rail = dock?.querySelector('.hud-dock-main');
  if (!dock || !rail) return;
  for (const selector of MOVED) {
    const el = document.querySelector(selector);
    if (!el) continue;
    const marker = document.createComment(`hud-dock: ${selector}`);
    el.before(marker);
    homes.set(el, marker);
  }
  window.addEventListener('desktop:immersive', sync);
  sync();
}
