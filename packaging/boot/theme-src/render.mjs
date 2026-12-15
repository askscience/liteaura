// Draws the images of the GRUB and Plymouth boot themes and builds the GRUB
// fonts. See README.md next to this file. Outputs are committed.
//
//   node packaging/boot/theme-src/render.mjs
import { createRequire } from 'node:module';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(HERE, '../../..');
const GRUB = join(REPO, 'packaging/boot/grub-theme/liteaura');
const PLY = join(REPO, 'packaging/boot/plymouth/liteaura');
const FONTS = join(REPO, 'website/static/assets/fonts');

function loadPlaywright() {
    const tries = [process.env.PLAYWRIGHT_MODULE, 'playwright', join(REPO, 'node_modules/playwright')];
    const req = createRequire(import.meta.url);
    for (const name of tries.filter(Boolean)) {
        try { return req(name); } catch { /* next */ }
    }
    // The npx cache the website recorder uses.
    const npx = join(process.env.HOME || '', '.npm/_npx');
    for (const dir of safeList(npx)) {
        try { return req(join(npx, dir, 'node_modules/playwright')); } catch { /* next */ }
    }
    throw new Error('playwright not found: set PLAYWRIGHT_MODULE to its directory');
}
function safeList(dir) { try { return readdirSync(dir); } catch { return []; } }

// ── shapes ──────────────────────────────────────────────────────────────
const favicon = readFileSync(join(REPO, 'web/favicon.svg'), 'utf8');
const NINE = favicon.match(/ d="([^"]+)"/)[1];
const NINE_T = 'transform="translate(0,1706) scale(0.1,-0.1)"';
const nine = (fill, extra = '') => `<svg viewBox="0 0 1186 1706" ${extra}><path fill="${fill}" d="${NINE}" ${NINE_T}/></svg>`;

function simpleIcon(name) {
    const d = readFileSync(join(HERE, 'icons', `${name}.svg`), 'utf8').match(/ d="([^"]+)"/)[1];
    return `<svg viewBox="0 0 24 24"><path fill="currentColor" d="${d}"/></svg>`;
}
const line = (body) => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">${body}</svg>`;

// GRUB picks the icon of an entry from its first --class with a file here.
const GLYPHS = {
    liteaura: nine('currentColor', 'style="width:17px;height:24px"'),
    windows: '<svg viewBox="0 0 24 24"><path fill="currentColor" d="M3 3h8.5v8.5H3zM12.5 3H21v8.5h-8.5zM3 12.5h8.5V21H3zM12.5 12.5H21V21h-8.5z"/></svg>',
    apple: simpleIcon('apple'),
    debian: simpleIcon('debian'),
    ubuntu: simpleIcon('ubuntu'),
    fedora: simpleIcon('fedora'),
    arch: simpleIcon('archlinux'),
    opensuse: simpleIcon('opensuse'),
    manjaro: simpleIcon('manjaro'),
    mint: simpleIcon('linuxmint'),
    pop: simpleIcon('popos'),
    linux: simpleIcon('linux'),
    efi: line('<rect x="6" y="6" width="12" height="12" rx="2"/><path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4"/>'),
    advanced: line('<path d="M4 7h16M4 12h16M4 17h10"/>'),
    back: line('<path d="M15 5l-7 7 7 7"/>'),
    kernel: line('<path d="M12 3l8 4.5v9L12 21l-8-4.5v-9z"/>'),
    safe: line('<rect x="3" y="4" width="18" height="13" rx="2"/><path d="M8 21h8M12 17v4"/>'),
    recovery: line('<path d="M4 6l5 5-5 5M12 18h8"/>'),
    memtest: line('<rect x="3" y="7" width="18" height="10" rx="1.5"/><path d="M7 10v4M11 10v4M15 10v4"/>'),
    firmware: line('<path d="M5 8h8M17 8h2M5 16h2M11 16h8"/><circle cx="15" cy="8" r="2"/><circle cx="9" cy="16" r="2"/>'),
};

// ── page helpers ────────────────────────────────────────────────────────
const fontUrl = (f) => pathToFileURL(join(FONTS, f)).href;
const HEAD = `<!doctype html><meta charset="utf-8"><style>
@font-face{font-family:Inter;font-weight:400;src:url(${fontUrl('Inter-Regular.woff2')})}
@font-face{font-family:'Inter Display';font-weight:600;src:url(${fontUrl('InterDisplay-SemiBold.woff2')})}
@font-face{font-family:Serif;font-style:italic;src:url(${fontUrl('InstrumentSerif-Italic.woff2')})}
*{box-sizing:border-box;margin:0}html,body{background:transparent;overflow:hidden}
body{font-family:Inter;position:relative}
</style>`;

const work = mkdtempSync(join(tmpdir(), 'boot-theme-'));
let page;
async function shot(out, w, h, body, { clip } = {}) {
    const file = join(work, 'p.html');
    writeFileSync(file, `${HEAD}<style>html,body{width:${w}px;height:${h}px}</style>${body}`);
    await page.setViewportSize({ width: w, height: h });
    await page.goto(pathToFileURL(file).href);
    await page.evaluate(() => document.fonts.ready);
    mkdirSync(dirname(out), { recursive: true });
    await page.screenshot({ path: out, omitBackground: true, clip: clip || { x: 0, y: 0, width: w, height: h } });
}

// ── GRUB ────────────────────────────────────────────────────────────────
async function grub() {
    // theme.txt.in is hand-written: only the generated files go.
    rmSync(join(GRUB, 'icons'), { recursive: true, force: true });
    for (const f of safeList(GRUB)) if (/\.(png|pf2)$/.test(f)) rmSync(join(GRUB, f));
    mkdirSync(join(GRUB, 'icons'), { recursive: true });

    // GRUB stretches the background to the screen: only soft shapes here,
    // the logo is a separate image that keeps its size.
    await shot(join(GRUB, 'background.png'), 1920, 1080, `<style>
body{background:#0b0a10}
.l{position:absolute;left:0;top:0;bottom:0;width:40%;background:
 radial-gradient(circle at 35% 42%,rgba(150,110,255,.5),transparent 55%),
 radial-gradient(circle at 70% 76%,rgba(110,200,255,.35),transparent 50%),#0f0d17}
.l:after{content:'';position:absolute;right:0;top:0;bottom:0;width:1px;background:rgba(255,255,255,.05)}
</style><div class=l></div>`);

    await shot(join(GRUB, 'brand.png'), 520, 330, `<style>
.logo{position:absolute;left:4px;top:0;height:200px;color:#f6f4ff}
.logo svg{height:200px;width:auto}
h1{position:absolute;left:0;top:226px;font-family:'Inter Display';font-weight:600;font-size:72px;letter-spacing:-.03em;color:#eef0f6;line-height:1}
h1 em{font-family:Serif;font-weight:400;font-style:italic;letter-spacing:0}
</style><div class=logo>${nine('#f6f4ff', 'style="height:200px"')}</div><h1>Lite<em>Aura</em></h1>`);

    for (const [name, glyph] of Object.entries(GLYPHS)) {
        await shot(join(GRUB, 'icons', `${name}.png`), 44, 44, `<style>
.p{position:absolute;inset:0;border-radius:12px;background:rgba(255,255,255,.07);display:grid;place-items:center;color:rgba(255,255,255,.85)}
.p svg{width:22px;height:22px}
</style><div class=p>${glyph}</div>`);
    }

    // Selected row: a rounded box with a short accent bar on the left, cut
    // into the nine pieces GRUB stretches around the entry.
    const R = 16;
    const S = 2 * R + 2;
    const box = `<style>
.b{position:absolute;inset:0;border-radius:${R}px;background:rgba(255,255,255,.085)}
.a{position:absolute;left:7px;top:12px;bottom:12px;width:3px;border-radius:2px;background:#a9b4ff}
</style><div class=b></div><div class=a></div>`;
    const pieces = {
        nw: [0, 0, R, R], n: [R, 0, 2, R], ne: [R + 2, 0, R, R],
        w: [0, R, R, 2], c: [R, R, 2, 2], e: [R + 2, R, R, 2],
        sw: [0, R + 2, R, R], s: [R, R + 2, 2, R], se: [R + 2, R + 2, R, R],
    };
    for (const [k, [x, y, width, height]] of Object.entries(pieces)) {
        await shot(join(GRUB, `select_${k}.png`), S, S, box, { clip: { x, y, width, height } });
        // Every row gets an empty box of the same size, so GRUB places the
        // selected row exactly where it stood before.
        await shot(join(GRUB, `item_${k}.png`), S, S, '', { clip: { x, y, width, height } });
    }

    await shot(join(GRUB, 'scroll_c.png'), 4, 4, '<style>body{background:rgba(255,255,255,.07)}</style>');
    // The countdown: a thin bar that fills while GRUB waits. GRUB makes a
    // progress bar at least a line of text tall, so the track's box has
    // empty borders 13 px high around a 2 px middle.
    await shot(join(GRUB, 'bar_c.png'), 4, 2, '<style>body{background:rgba(255,255,255,.12)}</style>');
    for (const [k, w, h] of [['nw', 1, 13], ['n', 1, 13], ['ne', 1, 13], ['w', 1, 2], ['e', 1, 2], ['sw', 1, 13], ['s', 1, 13], ['se', 1, 13]]) {
        await shot(join(GRUB, `bar_${k}.png`), w, h, '');
    }
    await shot(join(GRUB, 'barfill_c.png'), 4, 2, '<style>body{background:#b49cff}</style>');
    await shot(join(GRUB, 'thumb_c.png'), 4, 4, '<style>body{background:rgba(255,255,255,.32)}</style>');

    // Bitmap fonts: Latin with accents, arrows, bullets, the chevron.
    const range = '0x20-0x7e,0xa0-0x17f,0x2010-0x2027,0x2039-0x203a,0x2190-0x2193';
    const mk = (src, size, out) => execFileSync('grub-mkfont', ['-s', String(size), '-r', range, '-o', join(GRUB, out), src], { stdio: 'ignore' });
    mk('/usr/share/fonts/opentype/inter/Inter-Regular.otf', 24, 'inter-regular-24.pf2');
    mk('/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf', 14, 'mono-14.pf2');
}

// ── Plymouth ────────────────────────────────────────────────────────────
const STROKE_FRAMES = 40;
const WORD_FRAMES = 12;
const ease = (t) => (t < 0 ? 0 : t > 1 ? 1 : 1 - Math.pow(1 - t, 3));

async function plymouth() {
    for (const f of safeList(PLY)) if (f.endsWith('.png')) rmSync(join(PLY, f));
    mkdirSync(PLY, { recursive: true });

    // The aura is one still image: Plymouth draws in software, and moving
    // or fading screen-sized sprites every frame made the splash stutter.
    // Both blobs sit where the mockup's drift starts; the canvas centre is
    // the logo's centre.
    await shot(join(PLY, 'aura.png'), 1600, 1400, `<style>
.b{position:absolute;width:760px;height:760px;border-radius:50%;filter:blur(70px)}
.v{left:${800 - 380 - 30}px;top:${700 - 380 - 40}px;background:radial-gradient(circle,rgba(150,110,255,.75),transparent 62%)}
.u{left:${800 - 380 + 38}px;top:${700 - 380 + 86}px;background:radial-gradient(circle,rgba(110,200,255,.55),transparent 62%)}
</style><div class="b v"></div><div class="b u"></div>`);

    // The 9, 190 px tall, in a 160×220 frame so the stroke never clips.
    const frame = (inner) => `<style>svg{position:absolute;left:14px;top:15px;width:132px;height:190px;overflow:visible}</style>${inner}`;
    await shot(join(PLY, 'logo.png'), 160, 220, frame(nine('#f4f2ff')));
    const strokeSvg = (p) => `<svg viewBox="0 0 1186 1706"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">
<stop offset="0" stop-color="#d8ccff"/><stop offset="1" stop-color="#aee2ff"/></linearGradient></defs>
<path id=s fill="none" stroke="url(#g)" stroke-width="420" stroke-linecap="round" stroke-linejoin="round" d="${NINE}" ${NINE_T}/></svg>
<script>const s=document.getElementById('s');const L=s.getTotalLength();s.style.strokeDasharray=L;s.style.strokeDashoffset=L*(1-${p});</script>`;
    for (let i = 0; i < STROKE_FRAMES; i++) {
        await shot(join(PLY, `stroke-${i}.png`), 160, 220, frame(strokeSvg(ease((i + 1) / STROKE_FRAMES))));
    }

    for (let i = 0; i < WORD_FRAMES; i++) {
        const sp = 0.5 - 0.18 * ease((i + 1) / WORD_FRAMES);
        await shot(join(PLY, `word-${i}.png`), 560, 60, `<style>
.w{position:absolute;left:0;right:0;top:8px;text-align:center;font-family:'Inter Display';font-weight:600;font-size:34px;
color:#eef0f6;letter-spacing:${sp}em;padding-left:${sp}em;line-height:44px}</style><div class=w>LITEAURA</div>`);
    }

    await shot(join(PLY, 'bar-track.png'), 220, 2, '<style>body{background:rgba(255,255,255,.12)}</style>');
    await shot(join(PLY, 'bar-fill.png'), 220, 2, '<style>body{background:linear-gradient(90deg,#b49cff,#8fd3ff)}</style>');
    await shot(join(PLY, 'field.png'), 320, 48, `<style>.f{position:absolute;inset:0;border-radius:14px;
background:rgba(255,255,255,.07);border:1px solid rgba(255,255,255,.14)}</style><div class=f></div>`);
    await shot(join(PLY, 'bullet.png'), 10, 10, '<svg width=10 height=10><circle cx=5 cy=5 r=4 fill="#eef0f6"/></svg>');
    await shot(join(PLY, 'lock.png'), 28, 28, `<style>svg{width:28px;height:28px;color:rgba(255,255,255,.7)}</style>${line('<rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/>')}`);
}

const { chromium } = loadPlaywright();
const browser = await chromium.launch();
page = await browser.newPage({ deviceScaleFactor: 1 });
try {
    await grub();
    await plymouth();
} finally {
    await browser.close();
    rmSync(work, { recursive: true, force: true });
}
console.log('boot themes rendered:', GRUB, PLY);
