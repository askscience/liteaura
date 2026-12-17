/**
 * windowProbe — `plugin_dev_look` on the page's side.
 *
 * The builder asks (through a "probe" ask, never drawn) for the installed
 * plugin's window to be opened off screen at a phone's size and at a desktop
 * window's size. This module only measures: what sticks out, what is too small
 * to tap, what a tap cannot reach, what text is cut, what errors came up. The
 * server reads the numbers and writes the findings.
 *
 * A fresh copy of the window's module is imported for the probe, so a window
 * the user has open is not touched. Hit tests need the box inside the
 * viewport: it is moved there, measured and moved back within one task, so
 * nothing is painted and no tap can land on it.
 */

import { loadPluginCatalog } from './i18n.js';

const SIZES = [
  ['phone', 390, 700],
  ['desktop', 1100, 720],
];

/** The window is measured once it has not changed for QUIET_MS (its state
 *  fetched and drawn), or after SETTLE_MAX_MS whatever it is doing. */
const QUIET_MS = 700;
const SETTLE_MAX_MS = 6000;

const CONTROLS = 'button, a[href], input, select, textarea, [role="button"], [role="checkbox"], [role="switch"], [role="tab"], [tabindex]:not([tabindex="-1"])';

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Wait until `el` stops changing. */
async function settle(el) {
  let last = Date.now();
  const watcher = new MutationObserver(() => { last = Date.now(); });
  watcher.observe(el, { subtree: true, childList: true, characterData: true, attributes: true });
  const start = Date.now();
  try {
    await sleep(QUIET_MS);
    while (Date.now() - last < QUIET_MS && Date.now() - start < SETTLE_MAX_MS) await sleep(150);
  } finally {
    watcher.disconnect();
  }
}

/** `tag.class1.class2` of an element, short enough to quote. */
function describe(el) {
  if (!el || !el.tagName) return '?';
  // The plugin's own classes say more than the shared library's (`ui-…`).
  const all = typeof el.className === 'string' ? el.className.trim().split(/\s+/).filter(Boolean) : [];
  const classes = [...all.filter((c) => !c.startsWith('ui-')), ...all.filter((c) => c.startsWith('ui-'))].slice(0, 2);
  return [el.tagName.toLowerCase(), ...classes].join('.').slice(0, 80);
}

function unique(items, key) {
  const seen = new Set();
  return items.filter((item) => {
    const k = key(item);
    if (seen.has(k)) return false;
    seen.add(k);
    return true;
  });
}

/** Measure `el` laid out in `host`. Synchronous on purpose (see the top). */
function measure(host, el, w, h) {
  const style = host.style;
  const away = style.left;
  style.left = '0px';
  style.top = '0px';
  try {
    const box = el.getBoundingClientRect();
    const right = box.left + box.width;
    const all = [...el.querySelectorAll('*')];

    // Parts past the window's right edge, outermost only.
    const overflow = unique(
      all
        .map((child) => ({ child, px: Math.round(child.getBoundingClientRect().right - right) }))
        .filter(({ child, px }) => px > 2 && !child.closest('[hidden]') && child.getClientRects().length)
        .filter(({ child }, _, list) => !list.some((other) => other.child !== child && other.child.contains(child))),
      ({ child }) => describe(child),
    ).slice(0, 6).map(({ child, px }) => ({ el: describe(child), px }));

    const controls = [...el.querySelectorAll(CONTROLS)].filter((c) => c.getClientRects().length && !c.disabled);
    const tiny = [];
    const covered = [];
    const noevents = [];
    const unreachable = [];
    let unnamed = 0;
    for (const control of controls) {
      const r = control.getBoundingClientRect();
      if (r.width < 1 || r.height < 1) continue;
      if (control.type !== 'hidden' && (r.width < 32 || r.height < 32) && !control.matches('input[type="range"]')) {
        tiny.push({ el: describe(control), w: Math.round(r.width), h: Math.round(r.height) });
      }
      if (getComputedStyle(control).pointerEvents === 'none') {
        unreachable.push(control);
        continue;
      }
      const x = r.left + r.width / 2;
      const y = r.top + r.height / 2;
      if (x >= 0 && y >= 0 && x < innerWidth && y < innerHeight && y < box.bottom && x < right) {
        const hit = document.elementFromPoint(x, y);
        if (hit && hit !== control && !control.contains(hit) && el.contains(hit)) {
          covered.push({ el: describe(control), by: describe(hit) });
        }
      }
      const name = control.getAttribute('aria-label') || control.title || control.textContent.trim()
        || control.getAttribute('placeholder') || control.labels?.[0]?.textContent?.trim();
      if (!name && control.matches('button, [role="button"]')) unnamed += 1;
    }

    // Clickable things a plugin draws without a control (board squares,
    // pieces) that a tap cannot reach.
    for (const child of all) {
      if (child.matches(CONTROLS) || !child.getClientRects().length) continue;
      if (getComputedStyle(child).cursor === 'pointer' && getComputedStyle(child).pointerEvents === 'none') {
        unreachable.push(child);
      }
    }

    // Outermost only: the icon inside an unreachable button says nothing more.
    for (const item of unreachable) {
      if (!unreachable.some((other) => other !== item && other.contains(item))) noevents.push(describe(item));
    }

    // Text wider than its own box, in a leaf that hides the rest.
    const cut = unique(
      all.filter((child) => child.children.length === 0 && child.textContent.trim()
        && child.scrollWidth > child.clientWidth + 2 && child.clientWidth > 0
        && getComputedStyle(child).overflowX !== 'visible'),
      describe,
    ).slice(0, 6).map(describe);

    const text = el.innerText.replace(/\s+/g, ' ').trim();
    return {
      w,
      h,
      ch: Math.round(el.scrollHeight),
      controls: controls.length,
      empty: !text && controls.length === 0,
      text: text.slice(0, 300),
      overflow,
      tiny: unique(tiny, (item) => item.el).slice(0, 6),
      covered: unique(covered, (item) => item.el).slice(0, 6),
      noevents: [...new Set(noevents)].slice(0, 6),
      cut,
      unnamed,
    };
  } finally {
    style.left = away;
  }
}

async function lookAt(name, w, h) {
  const errors = [];
  const onError = (event) => errors.push(String(event.message || event.reason?.message || event.reason || 'error').slice(0, 200));
  window.addEventListener('error', onError);
  window.addEventListener('unhandledrejection', onError);
  const host = document.createElement('div');
  host.setAttribute('aria-hidden', 'true');
  host.dataset.windowProbe = name;
  Object.assign(host.style, {
    position: 'fixed', left: '-40000px', top: '0px', width: `${w}px`, height: `${h}px`,
    display: 'flex', overflow: 'hidden', zIndex: '2147483646', pointerEvents: 'none',
  });
  document.body.appendChild(host);
  // The window's own calls that fail: a window that cannot load its state is
  // empty, and an empty window has no layout problem to find.
  const failed = [];
  const realFetch = window.fetch;
  window.fetch = async (input, init) => {
    const res = await realFetch(input, init);
    const url = String(input?.url || input);
    if (!res.ok && url.includes(`/api/${name}/`)) {
      failed.push(`${(init?.method || 'GET').toUpperCase()} ${new URL(url, location.href).pathname} → ${res.status}`);
    }
    return res;
  };
  let mod = null;
  try {
    const url = new URL(`../plugins/${name}/plugin.js`, import.meta.url);
    url.searchParams.set('probe', String(Date.now()));
    await loadPluginCatalog(url);
    mod = (await import(url.href)).default;
    const el = mod?.mount?.();
    if (!(el instanceof Element)) {
      return { w, h, error: el ? 'mount() did not return an element' : 'mount() returned nothing' };
    }
    el.style.flex = '1 1 auto';
    el.style.minWidth = '0';
    // The host must take taps for the hit test; outside it, it never does.
    host.style.pointerEvents = 'auto';
    if (!el.isConnected) host.appendChild(el);
    await settle(el);
    const measured = measure(host, el, w, h);
    measured.errors = errors.slice(0, 4);
    measured.failed = [...new Set(failed)].slice(0, 4);
    return measured;
  } catch (err) {
    return { w, h, error: String(err?.message || err).slice(0, 300), errors: errors.slice(0, 4) };
  } finally {
    try { mod?.unmount?.(); } catch { /* the window's own cleanup failed: nothing to add */ }
    host.remove();
    window.fetch = realFetch;
    window.removeEventListener('error', onError);
    window.removeEventListener('unhandledrejection', onError);
  }
}

/** Measure `name`'s window at both sizes; the JSON the probe ask is answered with. */
export async function probeWindow(name) {
  const result = {};
  for (const [label, w, h] of SIZES) result[label] = await lookAt(name, w, h);
  let json = JSON.stringify(result);
  // The answer field has a limit: drop the window's text first.
  if (json.length > 5800) {
    for (const view of Object.values(result)) delete view.text;
    json = JSON.stringify(result).slice(0, 5800);
  }
  return json;
}
