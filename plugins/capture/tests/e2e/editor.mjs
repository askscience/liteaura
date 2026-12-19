// The editor in a private server under Xvfb: the preview rendered by the
// server (exact frame, pieces, playback), the render bar, the razor, an
// effect seen in the preview, a transition from the keyboard.
import { createRequire } from 'node:module';
import { execFileSync } from 'node:child_process';
import { mkdirSync } from 'node:fs';
// Under a headless sway (scripts/sway-headless.sh) Chromium is a Wayland client.
const WAYLAND = process.env.WAYLAND_DISPLAY ? ['--ozone-platform=wayland'] : [];
const { chromium } = createRequire(process.env.SHINY_PLAYWRIGHT_MODULE || import.meta.url)('playwright');

const T = process.argv[2];
const OUT = (process.env.CAPTURE_E2E_OUT || '/tmp') + '/';
const BASE = 'http://127.0.0.1:18731';
const log = (...a) => console.log('[e2e]', ...a);
const fails = [];
const check = (name, ok, extra = '') => { log(ok ? 'ok  ' : 'FAIL', name, extra); if (!ok) fails.push(name); };

async function api(path, opts = {}, token) {
  const r = await fetch(BASE + path, { ...opts, headers: { 'content-type': 'application/json', ...(token ? { authorization: `Bearer ${token}` } : {}), ...(opts.headers || {}) } });
  const text = await r.text();
  try { return { status: r.status, body: JSON.parse(text) }; } catch { return { status: r.status, body: text }; }
}

// Media in the test home: 8 s of colour bars with a tone.
const vids = `${T}/home/Videos`;
mkdirSync(vids, { recursive: true });
const clip = `${vids}/bars.mp4`;
execFileSync('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', '-f', 'lavfi', '-i', 'testsrc2=s=1280x720:r=30:d=8', '-f', 'lavfi', '-i', 'sine=f=440:d=8', '-c:v', 'libx264', '-preset', 'ultrafast', '-g', '30', '-c:a', 'aac', '-shortest', clip]);

const reg = await api('/api/auth/register', { method: 'POST', body: JSON.stringify({ username: 'tester', password: 'correct horse battery' }) });
const token = reg.body?.token || reg.body?.data?.token;
const traveler = reg.body?.traveler || reg.body?.data?.traveler;
check('register', !!token);
await api('/api/plugins/activate', { method: 'POST', body: JSON.stringify({ name: 'capture' }) }, token);
const proj = await api('/api/capture/projects', { method: 'POST', body: JSON.stringify({ title: 'Editor E2E', media: [clip] }) }, token);
const pid = proj.body?.data?.id;
check('project with a linked video and sound', !!pid && proj.body.data.clips.length === 2 && proj.body.data.clips[0].link && proj.body.data.clips[0].link === proj.body.data.clips[1].link, JSON.stringify(proj.body).slice(0, 300));

const browser = await chromium.launch({ headless: false, args: [...WAYLAND, '--window-position=0,0', '--window-size=1920,1080', '--autoplay-policy=no-user-gesture-required'] });
const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 1 });
await ctx.addCookies([{ name: 'shiny_token', value: token, url: BASE }]);
await ctx.addInitScript(([tk, tr]) => {
  localStorage.setItem('token', tk);
  localStorage.setItem('traveler', JSON.stringify(tr));
  localStorage.setItem('onboarding.done', '1');
}, [token, traveler]);
const page = await ctx.newPage();
const errors = [];
page.on('pageerror', (e) => errors.push(String(e)));
page.on('response', (r) => { if (r.status() >= 400) errors.push(`${r.status()} ${r.url()}`); });
page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
await page.goto(BASE + '/', { waitUntil: 'domcontentloaded' });
await page.waitForTimeout(3000);
await page.evaluate(async () => { const m = await import('/js/tiles.js'); await m.activatePlugin('capture'); await new Promise((r) => setTimeout(r, 1000)); await m.openPluginWindow('capture', { focus: true }); });
await page.waitForTimeout(1500);
await page.evaluate((id) => window.dispatchEvent(new CustomEvent('capture:open-project', { detail: { id } })), pid);
await page.waitForSelector('.capture-ed-work:not([hidden]) .ui-tl-clip', { timeout: 10000 }).catch(() => {});

// The exact frame.
const framed = await page.waitForFunction(() => { const i = document.querySelector('.capture-pv-frame'); return i && i.naturalWidth > 0; }, null, { timeout: 15000 }).then(() => true, () => false);
check('exact frame shown', framed);
log('codec', await page.evaluate(() => (window.MediaSource?.isTypeSupported('video/mp4; codecs="avc1.640028"') ? 'h264' : 'vp9')));

// The render bar fills in.
const ready = await page.waitForFunction(() => document.querySelectorAll('.ui-tl-band-run.is-ready').length > 0 && !document.querySelector('.ui-tl-band-run.is-queued, .ui-tl-band-run.is-busy, .ui-tl-band-run.is-idle'), null, { timeout: 40000 }).then(() => true, () => false);
check('render bar ready', ready, await page.evaluate(() => [...document.querySelectorAll('.ui-tl-band-run')].map((x) => x.className).join(',')));
await page.screenshot({ path: OUT + 'editor-paused.png' });

// Playback through Media Source Extensions, on the audio clock.
await page.click('.capture-ed-transport .ui-tool[title="Play"]');
await page.waitForTimeout(3000);
const playing = await page.evaluate(() => {
  const v = document.querySelector('.capture-pv-video');
  return { hidden: v.hidden, t: v.currentTime, paused: v.paused, time: document.querySelector('.capture-ed-time').textContent, buffered: v.buffered.length ? v.buffered.end(v.buffered.length - 1) : 0 };
});
check('plays', !playing.hidden && playing.t > 1.5 && !playing.paused, JSON.stringify(playing));
await page.screenshot({ path: OUT + 'editor-playing.png' });
await page.keyboard.press('Space');
await page.waitForTimeout(800);

// Razor on every track at the playhead (Ctrl+K): the linked pair splits.
await page.focus('.capture-timeline');
await page.keyboard.press('Control+k');
await page.waitForTimeout(1200);
let p = (await api(`/api/capture/projects/${pid}`, {}, token)).body.data;
check('razor cut both tracks', p.clips.length === 4, `${p.clips.length} clips`);

// A colour change shows in the exact frame: saturation 0 → grey.
const v1 = p.clips.find((c) => c.track === 'v1' && c.at < 0.01);
await api(`/api/capture/projects/${pid}`, { method: 'PUT', body: JSON.stringify({ ops: [{ op: 'set_fx', clip: v1.id, saturation: 0 }] }) }, token);
await page.evaluate(() => { document.querySelector('.capture-ed-transport .ui-tool[title^="Previous edit"]')?.click(); });
const grey = await page.waitForFunction(() => {
  const i = document.querySelector('.capture-pv-frame');
  if (!i || !i.naturalWidth) return false;
  const c = document.createElement('canvas');
  c.width = 64; c.height = 36;
  const g = c.getContext('2d');
  g.drawImage(i, 0, 0, 64, 36);
  const d = g.getImageData(0, 0, 64, 36).data;
  let spread = 0;
  for (let k = 0; k < d.length; k += 4) spread = Math.max(spread, Math.abs(d[k] - d[k + 1]), Math.abs(d[k + 1] - d[k + 2]));
  return spread < 24;
}, null, { timeout: 15000 }).then(() => true, () => false);
check('effect visible in the preview', grey);
await page.screenshot({ path: OUT + 'editor-grey.png' });

// Select the first clip, open the inspector, add a transition (Ctrl+D).
// The window learns the API's revision by polling (3 s) first.
await page.waitForTimeout(3500);
await page.click('.capture-ed-work .ui-tl-clip.capture-clip--video');
await page.waitForTimeout(500);
check('inspector sections', (await page.$$('.capture-ed-side .ui-disclosure')).length >= 4);
await page.focus('.capture-timeline');
await page.keyboard.press('Control+d');
await page.waitForTimeout(1500);
p = (await api(`/api/capture/projects/${pid}`, {}, token)).body.data;
check('transition added', (p.transitions || []).some((x) => x.kind === 'dissolve'), JSON.stringify(p.transitions));
await page.screenshot({ path: OUT + 'editor-inspector.png' });

// The Media panel: imported files wait there and drop onto any track.
const png = `${vids}/card.png`;
const wav = `${vids}/tone.wav`;
const bars2 = `${vids}/bars2.mp4`;
execFileSync('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', '-f', 'lavfi', '-i', 'color=c=red:s=640x360', '-frames:v', '1', png]);
execFileSync('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-y', '-f', 'lavfi', '-i', 'sine=f=880:d=3', wav]);
execFileSync('cp', [clip, bars2]);
p = (await api(`/api/capture/projects/${pid}`, {}, token)).body.data;
const imp = await api(`/api/capture/projects/${pid}`, { method: 'PUT', body: JSON.stringify({ revision: p.revision, import: [png, wav], place: false }) }, token);
const [pngId, wavId] = imp.body?.data?.created || [];
check('import without placing', imp.body?.data?.clips.length === p.clips.length && !!pngId && !!wavId, JSON.stringify(imp.body).slice(0, 200));
await page.waitForTimeout(3500);
await page.click('.capture-ed-tabs .ui-tab:first-child');
await page.waitForTimeout(300);
check('media panel lists every file', (await page.$$('.capture-media-item')).length === 3);
await page.screenshot({ path: OUT + 'editor-media.png' });

// Drag and drop with synthetic events (one DataTransfer from dragstart to drop).
const drop = (sel, where) => page.evaluate(async ([sel, where]) => {
  const dt = new DataTransfer();
  const src = sel.startsWith('{') ? null : document.querySelector(sel);
  if (src) src.dispatchEvent(new DragEvent('dragstart', { bubbles: true, dataTransfer: dt }));
  else dt.setData('application/x-shiny-file', sel);
  const scroller = document.querySelector('.capture-timeline .ui-tl-scroll');
  const lane = where.track ? document.querySelector(`.capture-timeline .ui-tl-lane[data-track="${where.track}"] .ui-tl-lane-body`) : null;
  const sr = scroller.getBoundingClientRect();
  const last = [...document.querySelectorAll('.capture-timeline .ui-tl-lane')].pop().getBoundingClientRect();
  const r = lane ? lane.getBoundingClientRect() : null;
  const clientX = (r ? r.left : sr.left + 190) + where.x;
  const clientY = r ? r.top + r.height / 2 : Math.min(last.bottom + 6, sr.bottom - 2);
  const target = lane || scroller;
  const o = { bubbles: true, cancelable: true, dataTransfer: dt, clientX, clientY, ctrlKey: !!where.ctrl };
  target.dispatchEvent(new DragEvent('dragover', o));
  target.dispatchEvent(new DragEvent('drop', o));
  if (src) src.dispatchEvent(new DragEvent('dragend', { bubbles: true, dataTransfer: dt }));
  await new Promise((res) => setTimeout(res, 1500));
}, [sel, where]);
await drop(`.capture-media-item[data-media="${wavId}"]`, { track: 'a2', x: 60 });
p = (await api(`/api/capture/projects/${pid}`, {}, token)).body.data;
check('sound dropped on the second audio track', p.clips.some((c) => c.media === wavId && c.track === 'a2'), JSON.stringify(p.clips.map((c) => [c.media, c.track, c.at])));
const tracksBefore = p.tracks.length;
await drop(`.capture-media-item[data-media="${pngId}"]`, { x: 40 });
p = (await api(`/api/capture/projects/${pid}`, {}, token)).body.data;
const pc = p.clips.find((c) => c.media === pngId);
check('picture dropped below the tracks makes a new one', !!pc && p.tracks.length === tracksBefore + 1 && !['v1', 'v2'].includes(pc.track), JSON.stringify(p.tracks.map((x) => x.id)));
const dur0 = p.duration;
await drop(JSON.stringify({ path: 'Videos/bars2.mp4', name: 'bars2.mp4' }), { track: 'v1', x: 4, ctrl: true });
p = (await api(`/api/capture/projects/${pid}`, {}, token)).body.data;
check('a file from Files inserted on V1', p.media.length === 4 && p.duration > dur0 + 7, `${p.media.length} media, ${dur0} → ${p.duration}`);
await page.waitForTimeout(500);
await page.screenshot({ path: OUT + 'editor-dropped.png' });

const real = errors.filter((e) => !/installer\/health|Failed to load resource|\/themes\/[^/]+\/icons\//.test(e));
check('no page errors', real.length === 0, real.slice(0, 6).join(' | '));
await browser.close();
log(fails.length ? `${fails.length} failed: ${fails.join(', ')}` : 'all passed');
process.exit(fails.length ? 1 : 0);
