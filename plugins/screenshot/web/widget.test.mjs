// Run: node plugins/screenshot/web/widget.test.mjs
//
// The Screenshot widget (widget.js) against a small DOM shim with stubbed
// core imports and capture.js: every size, no shot yet and the server away,
// the three capture buttons (the same flow as the window), the thumbnail
// opening the editor, no X11 / a remote client turning the buttons off, the
// 1x1 button's setting, and unmount clearing its timer and listeners.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import vm from 'node:vm';

/* The shared web/ui helpers the widget imports, from their real sources. */
const sharedFn = (file, name) => readFileSync(join(dirname(fileURLToPath(import.meta.url)), '../../../web/ui/components', file), 'utf8')
  .match(new RegExp(`^export function ${name}\\([\\s\\S]*?^}\n`, 'm'))[0].replace(/^export /, '');
const sharedUi = sharedFn('widgetRecent.js', 'widgetStylesheet');

const here = dirname(fileURLToPath(import.meta.url));
const source = readFileSync(join(here, 'widget.js'), 'utf8')
  .replace(/^import\s+[\s\S]*?;[ \t]*\n?/gm, '')
  .replace(/import\.meta\.url/g, "'http://x/plugins/screenshot/widget.js?v=1'")
  .replace(/^export default /m, '__exports.default = ');

/* ── DOM shim ─────────────────────────────────────────────────── */

function makeElement(tag) {
  const el = {
    tagName: String(tag).toUpperCase(),
    children: [],
    attrs: {},
    style: {},
    className: '',
    title: '',
    disabled: false,
    _listeners: {},
    _parent: null,
    append(...kids) { for (const k of kids) if (k) { k._parent = el; el.children.push(k); } },
    appendChild(k) { el.append(k); return k; },
    remove() { if (el._parent) el._parent.children = el._parent.children.filter((c) => c !== el); el._parent = null; },
    setAttribute(n, v) { el.attrs[n] = String(v); },
    getAttribute(n) { return el.attrs[n] ?? null; },
    removeAttribute(n) { delete el.attrs[n]; },
    addEventListener(type, fn) { (el._listeners[type] ||= []).push(fn); },
    click() {
      const ev = { type: 'click', stopped: false, stopPropagation() { this.stopped = true; } };
      for (let n = el; n && !ev.stopped; n = n._parent) for (const fn of n._listeners.click || []) fn(ev);
    },
    all(cls) { const out = []; const walk = (n) => n.children.forEach((k) => { if (k.classList.contains(cls)) out.push(k); walk(k); }); walk(el); return out; },
    find(cls) { return el.all(cls)[0] || null; },
    get text() { return [el.textContent, ...el.children.map((k) => k.text)].filter(Boolean).join(' | '); },
  };
  let text = '';
  Object.defineProperty(el, 'textContent', {
    get() { return text; },
    set(v) { text = String(v ?? ''); el.children = []; },
  });
  el.classList = {
    _r: () => String(el.className || '').split(/\s+/).filter(Boolean),
    add(...c) { el.className = [...new Set([...this._r(), ...c])].join(' '); },
    remove(...c) { el.className = this._r().filter((x) => !c.includes(x)).join(' '); },
    toggle(c, on) { const want = on === undefined ? !this.contains(c) : !!on; if (want) this.add(c); else this.remove(c); return want; },
    contains(c) { return this._r().includes(c); },
  };
  el.dataset = {};
  return el;
}

const head = makeElement('head');
const document = { head, createElement: makeElement, getElementById: (id) => head.children.find((c) => c.id === id) || null };

const listeners = {};
const sent = [];
const window = {
  addEventListener: (type, fn) => { (listeners[type] ||= []).push(fn); },
  removeEventListener: (type, fn) => { listeners[type] = (listeners[type] || []).filter((f) => f !== fn); },
  dispatchEvent: (ev) => { sent.push(ev); for (const fn of [...(listeners[ev.type] || [])]) fn(ev); },
};
class CustomEvent { constructor(type, init = {}) { this.type = type; this.detail = init.detail; } }

/* Timers that only run when the test says so. */
const timers = new Map();
let timerSeq = 0;
const setTimeout = (fn, ms) => { timerSeq += 1; timers.set(timerSeq, { fn, ms }); return timerSeq; };
const clearTimeout = (id) => { timers.delete(id); };


/* ── Core stubs, capture.js and a fake plugin API ─────────────── */

const icon = (name) => { const el = makeElement('span'); el.className = 'ui-icon'; el.attrs['data-icon'] = name; return el; };
const iconButton = ({ icon: name, label, className, onClick, disabled } = {}) => {
  const el = makeElement('button');
  el.className = `ui-btn ui-btn--icon ${className || ''}`;
  el.append(icon(name));
  el.title = label;
  el.disabled = !!disabled;
  if (onClick) el.addEventListener('click', onClick);
  return el;
};
const widgetHead = ({ label }) => { const el = makeElement('div'); el.className = 'ui-widget-head'; el.textContent = label; return el; };
const widgetAction = ({ icon: name, label, onClick, tone }) => {
  const el = makeElement('button');
  el.className = `ui-widget-action is-${tone}`;
  el.title = label;
  el.append(icon(name));
  el.addEventListener('click', (e) => { e.stopPropagation(); onClick?.(e); });
  return el;
};

let api = {};
let apiDown = false;
const apiFetch = async (url) => {
  if (apiDown) throw new Error('down');
  const u = new URL(url, 'http://x');
  return { success: true, data: api[u.pathname]?.(u) ?? {} };
};
const t = (key, params, fallback) => fallback ?? key;
const getLocale = () => 'en';

let status = { supported: true, remote: false };
const getStatus = async () => status;
const taken = [];
let nextShot = null;
const takeScreenshot = async (opts) => { taken.push(opts); return nextShot; };
const openedShots = [];
const openInWindow = async (id) => { openedShots.push(id); };

const __exports = {};
const context = vm.createContext({
  document, window, CustomEvent, URL, JSON, Date, Math, Map, Number, String, Array, Boolean, Promise, encodeURIComponent,
  setTimeout, clearTimeout, console,
  icon, iconButton, widgetHead, widgetAction, apiFetch, t, getLocale, getStatus, takeScreenshot, openInWindow, __exports,
});
vm.runInContext(`${sharedUi}\n${source}`, context);
const widget = __exports.default.shot;
assert.ok(widget?.mount, 'the module exports shot');

const plain = (x) => JSON.parse(JSON.stringify(x));
const settle = async () => { for (let i = 0; i < 10; i += 1) await new Promise((r) => setImmediate(r)); };

function mount(size, config = {}) {
  const el = makeElement('div');
  el.className = 'ui-widget';
  let visible = null;
  const ctx = {
    plugin: 'screenshot', widget: 'shot', size, config,
    setConfig(patch) { Object.assign(config, patch); },
    open() {},
    visible: () => true,
    onVisible: (cb) => { visible = cb; return () => { visible = null; }; },
  };
  const ctrl = widget.mount(el, ctx);
  return { el, ctrl, ctx, hasVisible: () => !!visible };
}
const btn = (w, title) => w.el.all('ui-btn').find((b) => b.title === title);

/* ── No shot yet, then the server away ───────────────────────── */
api = { '/api/screenshot/shots': () => ({ shots: [], count: 0 }) };
let w = mount({ w: 2, h: 2 });
await settle();
assert.ok(head.children.some((c) => String(c.href).includes('/plugins/screenshot/widget.css?v=1')), 'its stylesheet loads with the version query');
assert.match(w.el.text, /No screenshots yet/);
assert.equal(w.el.all('ui-btn').length, 3, 'three capture buttons');
w.ctrl.unmount();

apiDown = true;
w = mount({ w: 4, h: 2 });
await settle();
assert.match(w.el.text, /not answering/);
assert.ok(w.el.all('ui-btn').every((b) => b.disabled), 'the server away: the buttons are off');
w.ctrl.unmount();
apiDown = false;

/* ── The last shot, every size ───────────────────────────────── */
const S1 = { id: 's1', mode: 'window', source: 'Files', output_width: 900, output_height: 600, created_at: new Date().toISOString(), thumb_url: '/api/screenshot/shots/s1/thumb?v=1' };
api = { '/api/screenshot/shots': (u) => { assert.equal(u.searchParams.get('limit'), '1'); return { shots: [S1] }; } };
w = mount({ w: 2, h: 2 });
await settle();
const img = w.el.find('screenshot-w-thumb').children[0];
assert.equal(img.src, S1.thumb_url, '2x2: the thumbnail');
w.el.find('screenshot-w-thumb').click();
assert.deepEqual(openedShots, ['s1'], 'the thumbnail opens the shot in the editor');
w.ctrl.resize({ w: 4, h: 2 });
assert.match(w.el.text, /Files/, '4x2 names what was captured');
assert.match(w.el.text, /900 × 600/);
w.ctrl.resize({ w: 1, h: 1 });
assert.equal(w.el.children.length, 1, '1x1: one button');
assert.equal(w.el.find('ui-widget-action').title, 'Capture the whole screen');

/* ── Capturing ───────────────────────────────────────────────── */
w.ctrl.resize({ w: 4, h: 2 });
const S2 = { ...S1, id: 's2', mode: 'region', thumb_url: '/t2' };
nextShot = S2;
btn(w, 'Capture a region').click();
await settle();
assert.deepEqual(plain(taken.at(-1)), { mode: 'region', pick: false });
assert.match(w.el.text, /Region/, 'the new shot shows at once');
btn(w, 'Capture a window').click();
await settle();
assert.deepEqual(plain(taken.at(-1)), { mode: 'window', pick: true }, 'window: the user clicks one');
nextShot = null;
btn(w, 'Capture the whole screen').click();
await settle();
assert.deepEqual(plain(taken.at(-1)), { mode: 'full', pick: false });

/* A shot taken elsewhere (Print Screen) shows up. */
window.dispatchEvent(new CustomEvent('screenshot:taken', { detail: { shot: { ...S1, id: 's3', thumb_url: '/t3' } } }));
assert.equal(w.el.find('screenshot-w-thumb').children[0].src, '/t3');
w.ctrl.unmount();
assert.equal(timers.size, 0, 'unmount clears the refresh timer');
assert.equal((listeners['screenshot:taken'] || []).length, 0, 'unmount drops the listeners');
assert.equal((listeners['agent:actions'] || []).length, 0);
assert.ok(!w.hasVisible());

/* ── No screen to read, a remote client ──────────────────────── */
status = { supported: false };
w = mount({ w: 4, h: 2 });
await settle();
assert.match(w.el.text, /no screen to capture/);
assert.ok(w.el.all('ui-btn').every((b) => b.disabled && /no screen to capture/.test(b.title)), 'the buttons say why they are off');
w.ctrl.unmount();
status = { supported: true, remote: true };
w = mount({ w: 1, h: 1 });
await settle();
assert.ok(w.el.find('ui-widget-action').disabled && /machine itself/.test(w.el.find('ui-widget-action').title));
w.ctrl.unmount();
status = { supported: true, remote: false };

/* ── The 1x1 button's setting ────────────────────────────────── */
w = mount({ w: 1, h: 1 });
await settle();
const entries = widget.settings(w.ctx);
assert.equal(entries[0].type, 'heading');
assert.deepEqual(plain(entries.slice(1).map((e) => e.checked)), [true, false, false]);
entries[3].onClick();
assert.equal(w.ctx.config.mode, 'window');
assert.equal(w.el.find('ui-widget-action').title, 'Capture a window', 'the setting redraws the button');
w.el.find('ui-widget-action').click();
await settle();
assert.deepEqual(plain(taken.at(-1)), { mode: 'window', pick: true });
w.ctrl.unmount();

console.log('screenshot widget test passed');
