// Store screenshot of the editor (English UI, light theme, 1440×900 JPEG),
// in a private server under Xvfb. Content: the LiteAura tour video (no
// personal data) with music, a title graphic, captions, a colour grade,
// a Ken Burns move and a transition. STORE_VIDEO points at the video.
import { createRequire } from 'node:module';
import { execFileSync } from 'node:child_process';
import { mkdirSync, copyFileSync } from 'node:fs';
// Under a headless sway (scripts/sway-headless.sh) Chromium is a Wayland client.
const WAYLAND = process.env.WAYLAND_DISPLAY ? ['--ozone-platform=wayland'] : [];
const { chromium } = createRequire(process.env.SHINY_PLAYWRIGHT_MODULE || import.meta.url)('playwright');

const T = process.argv[2];
const OUT = (process.env.CAPTURE_E2E_OUT || '/tmp') + '/';
const BASE = 'http://127.0.0.1:18731';
const log = (...a) => console.log('[store]', ...a);

async function api(path, opts = {}, token) {
  const r = await fetch(BASE + path, { ...opts, headers: { 'content-type': 'application/json', ...(token ? { authorization: `Bearer ${token}` } : {}), ...(opts.headers || {}) } });
  const text = await r.text();
  try { return { status: r.status, body: JSON.parse(text) }; } catch { return { status: r.status, body: text }; }
}

const vids = `${T}/home/Videos`;
mkdirSync(vids, { recursive: true });
const tour = `${vids}/LiteAura tour.mp4`;
copyFileSync(process.env.STORE_VIDEO, tour);
const music = `${vids}/Soft piano.wav`;
execFileSync('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', '-f', 'lavfi', '-i',
  'sine=f=261.6:d=40,volume=0.2[a];sine=f=329.6:d=40,volume=0.15[b];sine=f=392:d=40,volume=0.12[c];[a][b][c]amix=inputs=3,tremolo=f=0.5:d=0.6',
  music]);

const reg = await api('/api/auth/register', { method: 'POST', body: JSON.stringify({ username: 'demo', password: 'correct horse battery' }) });
const token = reg.body?.token || reg.body?.data?.token;
const traveler = reg.body?.traveler || reg.body?.data?.traveler;
await api('/api/plugins/activate', { method: 'POST', body: JSON.stringify({ name: 'capture' }) }, token);
const proj = await api('/api/capture/projects', { method: 'POST', body: JSON.stringify({ title: 'LiteAura in 30 seconds', media: [tour] }) }, token);
const pid = proj.body.data.id;
const put = (ops) => api(`/api/capture/projects/${pid}`, { method: 'PUT', body: JSON.stringify({ ops }) }, token);
let p = (await api(`/api/capture/projects/${pid}`, {}, token)).body.data;
const v = p.clips.find((c) => c.track === 'v1');
await put([{ op: 'trim_clip', clip: v.id, out: 30 }, { op: 'razor', t: 9 }, { op: 'razor', t: 21 }]);
await api(`/api/capture/projects/${pid}`, { method: 'PUT', body: JSON.stringify({ import: [music], place: false }) }, token);
p = (await api(`/api/capture/projects/${pid}`, {}, token)).body.data;
const mm = p.media.find((m) => m.label.startsWith('Soft'));
const vs = p.clips.filter((c) => c.track === 'v1').sort((a, b) => a.at - b.at);
const html = `<!doctype html><html><body style="margin:0;display:flex;align-items:center;justify-content:center;height:100vh">
<div style="font:800 34vh/1 system-ui,sans-serif;color:#fff;letter-spacing:-.02em;text-shadow:0 .05em .3em rgba(0,0,0,.35);animation:in 900ms cubic-bezier(.2,.8,.2,1) both">Meet LiteAura</div>
<style>@keyframes in{from{opacity:0;transform:translateY(.3em) scale(.96)}}</style></body></html>`;
await put([
  { op: 'add_clip', media: mm.id, track: 'a2', at: 0, out: 30, volume: 0.5 },
  { op: 'set_fx', clip: vs[0].id, saturation: 1.25, contrast: 1.08, temperature: 5600, vignette: 0.35 },
  { op: 'set_keys', clip: vs[0].id, prop: 'scale', keys: [[0, 1], [9, 1.12]] },
  { op: 'add_transition', clip: vs[0].id, edge: 'out', kind: 'dissolve', dur: 1 },
  { op: 'add_transition', clip: vs[1].id, edge: 'out', kind: 'slide_left', dur: 0.8 },
  { op: 'add_overlay', html, at: 0.3, dur: 3.5, name: 'Title', rect: { x: 0.1, y: 0.36, w: 0.8, h: 0.28 } },
  { op: 'set_captions', captions: [{ at: 4, dur: 3, text: 'One desktop for your apps, files and AI' }, { at: 10, dur: 3.5, text: 'Record, edit and share in one place' }] },
]);
p = (await api(`/api/capture/projects/${pid}`, {}, token)).body.data;
const music1 = p.clips.find((c) => c.media === mm.id);
await put([{ op: 'duck', clips: [music1.id], amount_db: -10 }]).catch(() => {});

const browser = await chromium.launch({ headless: false, args: [...WAYLAND, '--window-position=0,0', '--window-size=1440,900'] });
const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1, locale: 'en-US' });
await ctx.addCookies([{ name: 'shiny_token', value: token, url: BASE }]);
await ctx.addInitScript(([tk, tr]) => {
  localStorage.setItem('token', tk);
  localStorage.setItem('traveler', JSON.stringify(tr));
  localStorage.setItem('onboarding.done', '1');
  localStorage.setItem('ui.theme.name', 'dusk');
  localStorage.setItem('language', 'en');
}, [token, traveler]);
const page = await ctx.newPage();
await page.goto(BASE + '/', { waitUntil: 'domcontentloaded' });
await page.waitForTimeout(3000);
await page.evaluate(async () => { const m = await import('/js/tiles.js'); await m.activatePlugin('capture'); await new Promise((r) => setTimeout(r, 1000)); await m.openPluginWindow('capture', { focus: true }); });
await page.waitForTimeout(1500);
await page.evaluate((id) => window.dispatchEvent(new CustomEvent('capture:open-project', { detail: { id } })), pid);
await page.waitForSelector('.capture-ed-work:not([hidden]) .ui-tl-clip', { timeout: 10000 });
// Maximise the window.
await page.evaluate(() => document.querySelector('section.capture-tile .tile-maximize, section.capture-tile [data-action="maximize"]')?.click());
await page.waitForTimeout(800);
// The playhead on the title, the first clip selected with Colour open.
await page.click('.capture-ed-work .ui-tl-clip.capture-clip--video');
await page.evaluate(() => { for (const d of document.querySelectorAll('.capture-ed-side .ui-disclosure')) d.open = /colour/i.test(d.querySelector('.ui-disclosure-title')?.textContent || ''); });
await page.focus('.capture-timeline');
await page.keyboard.press('Home');
for (let i = 0; i < 54; i++) await page.keyboard.press('ArrowRight');
// Wait for the graphic and the pieces around the playhead.
await page.waitForFunction(() => { const i = document.querySelector('.capture-pv-frame'); return i && i.naturalWidth > 0; }, null, { timeout: 30000 });
await page.waitForFunction(() => document.querySelectorAll('.ui-tl-band-run.is-ready').length > 0 && !document.querySelector('.ui-tl-band-run.is-partial'), null, { timeout: 180000 }).catch(() => log('band not settled'));
await page.keyboard.press('ArrowLeft');
await page.keyboard.press('ArrowRight');
await page.waitForTimeout(2500);
await page.mouse.move(1430, 890);
await page.screenshot({ path: OUT + '1-editor.jpg', type: 'jpeg', quality: 82 });
log('saved', OUT + '1-editor.jpg');
// The Media panel: what the project holds, ready to drag onto a track.
await page.click('.capture-ed-tabs button:has-text("Media")');
await page.waitForTimeout(1500);
await page.mouse.move(1430, 890);
await page.screenshot({ path: OUT + '3-media.jpg', type: 'jpeg', quality: 82 });
log('saved', OUT + '3-media.jpg');
await browser.close();
