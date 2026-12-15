import { apiFetch } from '../../js/api.js';

/**
 * capture/preview.js — the editor's preview, drawn by the server.
 *
 * Nothing is composed here. The server renders the timeline with the
 * export's own graph in pieces (2 s of picture, 10 s of sound, named by the
 * hash of what they show); this player only plays them:
 *
 *   - paused or scrubbing: one exact frame (JPEG), a draft from proxies at
 *     once and the full frame from the originals when the playhead rests;
 *   - playing: the pieces of picture appended to one <video> through Media
 *     Source Extensions, the pieces of sound scheduled in Web Audio. The
 *     audio clock is the master: when the next piece is not rendered yet
 *     the clock stops (the context is suspended) until it is.
 *
 * `onBand` gets the state of every piece for the timeline's render bar.
 */

const WIDTHS = [320, 480, 640, 960, 1280, 1920];
const AHEAD = 30;
const KEEP_BEHIND = 6;

function pickCodec() {
  const MS = window.MediaSource;
  if (!MS) return null;
  if (MS.isTypeSupported('video/mp4; codecs="avc1.640028"')) return 'h264';
  if (MS.isTypeSupported('video/webm; codecs="vp9"')) return 'vp9';
  return null;
}

/**
 * @param {{ stage: HTMLElement, getProject: () => any,
 *   onTime?: (t: number) => void, onBand?: (list: any[]) => void,
 *   onState?: (s: { playing: boolean, waiting: boolean, error?: string }) => void }} o
 */
export function previewPlayer(o) {
  const codec = pickCodec();
  const ext = codec === 'vp9' ? 'webm' : 'mp4';
  const img = document.createElement('img');
  img.className = 'capture-pv-frame';
  img.alt = '';
  img.decoding = 'async';
  const video = document.createElement('video');
  video.className = 'capture-pv-video';
  video.muted = true;
  video.playsInline = true;
  video.hidden = true;
  o.stage.append(video, img);

  let t = 0;
  let plan = null;
  let planAt = 0;
  let planBusy = false;
  let planTimer = 0;
  let playing = false;
  let session = null;   // one playback: { ms, sb, ctx, ctxStart, t0, appended:Set, scheduled:Set, queue:[], sources:[] }
  let frameReq = 0;
  let frameBusy = false;
  let frameWant = null;
  let fullTimer = 0;
  let lastUrl = '';
  let raf = 0;
  let destroyed = false;
  const bufs = new Map();   // key -> Promise<ArrayBuffer>
  let actx = null;

  const pid = () => encodeURIComponent(o.getProject()?.id || '');
  const width = () => {
    const r = o.stage.getBoundingClientRect();
    const want = Math.max(1, r.width) * (window.devicePixelRatio || 1);
    const p = o.getProject();
    const cap = p?.width || 1920;
    return Math.min(cap, WIDTHS.find((w) => w >= want) || WIDTHS[WIDTHS.length - 1]);
  };
  const emit = (extra = {}) => o.onState?.({ playing, waiting: !!session?.waiting, codec, ...extra });

  /* ── plan and render bar ─────────────────────────────────── */

  async function refresh() {
    if (destroyed || planBusy || !o.getProject()) return plan;
    planBusy = true;
    try {
      const r = await apiFetch(`/api/capture/projects/${pid()}/preview?t=${t.toFixed(3)}&w=${width()}&ahead=${AHEAD}&codec=${codec || 'h264'}`);
      plan = r?.data || plan;
      planAt = performance.now();
      if (plan) {
        o.onBand?.(plan.video.map((x) => ({ from: x.from, to: x.to, state: x.state === 'ready' && x.partial ? 'partial' : x.state })));
        if (plan.error) emit({ error: plan.error });
      }
    } catch (e) {
      emit({ error: e.message || String(e) });
    } finally {
      planBusy = false;
    }
    schedulePlan();
    return plan;
  }

  /** Poll while something near the playhead is not ready. */
  function schedulePlan() {
    clearTimeout(planTimer);
    if (destroyed || !plan) return;
    const near = [...plan.video, ...plan.audio].filter((x) => x.to > t - 2 && x.from < t + AHEAD);
    const open = near.some((x) => x.state !== 'ready' && x.state !== 'failed') || plan.preparing > 0;
    if (open || playing) planTimer = setTimeout(refresh, playing ? 700 : 350);
  }

  /* ── exact frames ────────────────────────────────────────── */

  function frame(at, full = false) {
    frameWant = { at, full };
    if (!frameBusy) pullFrame();
  }

  async function pullFrame() {
    const want = frameWant;
    if (!want || destroyed || !o.getProject()) return;
    frameWant = null;
    frameBusy = true;
    const id = ++frameReq;
    try {
      const w = want.full ? Math.min(o.getProject().width, Math.max(width(), 960)) : width();
      const res = await fetch(`/api/capture/projects/${pid()}/frame?t=${want.at.toFixed(4)}&w=${w}${want.full ? '&full=true' : ''}`, { credentials: 'same-origin' });
      if (res.ok && id === frameReq) {
        const blob = await res.blob();
        const url = URL.createObjectURL(blob);
        img.onload = () => { if (lastUrl && lastUrl !== url) URL.revokeObjectURL(lastUrl); lastUrl = url; };
        img.src = url;
      } else if (!res.ok) {
        emit({ error: (await res.text().catch(() => '')) || `HTTP ${res.status}` });
      }
    } catch (_) { /* offline */ }
    frameBusy = false;
    if (frameWant) pullFrame();
  }

  function still(at) {
    clearTimeout(fullTimer);
    frame(at, false);
    fullTimer = setTimeout(() => { if (!playing) frame(at, true); }, 350);
  }

  /* ── pieces ──────────────────────────────────────────────── */

  function fetchPiece(key, kind) {
    if (!bufs.has(key)) {
      const p = fetch(`/api/capture/pieces/${key}.${kind}`, { credentials: 'same-origin' })
        .then((r) => (r.ok ? r.arrayBuffer() : Promise.reject(new Error(`HTTP ${r.status}`))));
      p.catch(() => bufs.delete(key));
      bufs.set(key, p);
      if (bufs.size > 40) bufs.delete(bufs.keys().next().value);
    }
    return bufs.get(key);
  }

  function audioContext() {
    if (!actx) actx = new (window.AudioContext || window.webkitAudioContext)({ sampleRate: 48000, latencyHint: 'playback' });
    return actx;
  }

  /** The playhead while playing: the audio clock. */
  function clock(s = session) {
    if (!s) return t;
    return s.t0 + Math.max(0, s.ctx.currentTime - s.ctxStart);
  }

  async function startSession(from) {
    stopSession();
    if (!codec) { emit({ error: 'This browser plays neither H.264 nor VP9 through Media Source Extensions.' }); return; }
    const ctx = audioContext();
    await ctx.resume().catch(() => {});
    await ctx.suspend().catch(() => {});
    const ms = new MediaSource();
    const s = { ms, sb: null, ctx, ctxStart: ctx.currentTime, t0: from, appended: new Set(), scheduled: new Set(), sources: [], queue: [], appending: false, waiting: true, gen: 0 };
    session = s;
    video.src = URL.createObjectURL(ms);
    await new Promise((res) => ms.addEventListener('sourceopen', res, { once: true }));
    if (session !== s) return;
    s.sb = ms.addSourceBuffer(plan.mime);
    s.sb.mode = 'segments';
    s.sb.addEventListener('updateend', () => pumpAppend(s));
    video.hidden = false;
    loop();
  }

  function stopSession() {
    const s = session;
    session = null;
    if (!s) return;
    for (const src of s.sources) { try { src.stop(); } catch (_) { /* noop */ } }
    s.ctx.suspend().catch(() => {});
    video.pause();
    video.hidden = true;
    try { if (s.ms.readyState === 'open') s.ms.endOfStream(); } catch (_) { /* noop */ }
    URL.revokeObjectURL(video.src);
    video.removeAttribute('src');
  }

  function pumpAppend(s) {
    if (session !== s || !s.sb || s.sb.updating || s.appending) return;
    const next = s.queue.shift();
    if (!next) return;
    try {
      if (next.remove) s.sb.remove(next.remove[0], next.remove[1]);
      else { s.sb.timestampOffset = next.from; s.sb.appendBuffer(next.buf); }
    } catch (e) {
      emit({ error: e.message || String(e) });
    }
  }

  /** Feed what the next seconds need; true when the playhead can run. */
  function feed(s) {
    if (!plan) return false;
    const now = clock(s);
    let ok = true;
    // Picture: the pieces from the playhead to 6 s on.
    for (const x of plan.video) {
      if (x.to <= now || x.from > now + 6) continue;
      const tag = `${x.key}@${x.from}`;
      if (s.appended.has(tag)) continue;
      if (x.state !== 'ready') { if (x.from <= now + 0.25) ok = false; continue; }
      s.appended.add(tag);
      const p = fetchPiece(x.key, ext).then((buf) => {
        if (session !== s) return;
        s.queue.push({ from: x.from, buf });
        s.loaded = (s.loaded || new Set()).add(tag);
        pumpAppend(s);
      }, () => s.appended.delete(tag));
      void p;
    }
    for (const x of plan.video) {
      if (x.to <= now || x.from > now + 0.25) continue;
      if (!(s.loaded || new Set()).has(`${x.key}@${x.from}`)) ok = false;
    }
    // Sound: the pieces from the playhead to 12 s on.
    for (const x of plan.audio) {
      if (x.to <= now || x.from > now + 12) continue;
      const tag = `${x.key}@${x.from}`;
      if (s.scheduled.has(tag)) continue;
      if (x.state !== 'ready') { if (x.from <= now + 0.25) ok = false; continue; }
      s.scheduled.add(tag);
      fetchPiece(x.key, 'wav')
        .then((buf) => s.ctx.decodeAudioData(buf.slice(0)))
        .then((ab) => {
          if (session !== s) return;
          const src = s.ctx.createBufferSource();
          src.buffer = ab;
          src.connect(s.ctx.destination);
          const when = s.ctxStart + (x.from - s.t0);
          const off = Math.max(0, s.t0 - x.from);
          src.start(Math.max(when, s.ctx.currentTime), off + Math.max(0, s.ctx.currentTime - when));
          s.sources.push(src);
          (s.heard ||= new Set()).add(tag);
        }, () => s.scheduled.delete(tag));
    }
    for (const x of plan.audio) {
      if (x.to <= now || x.from > now + 0.25) continue;
      if (!(s.heard || new Set()).has(`${x.key}@${x.from}`)) ok = false;
    }
    // Drop what is behind.
    if (s.sb && !s.sb.updating && now - KEEP_BEHIND > 1 && (s.trimmed || 0) < now - KEEP_BEHIND - 4) {
      s.trimmed = now - KEEP_BEHIND;
      s.queue.push({ remove: [0, s.trimmed] });
      pumpAppend(s);
    }
    return ok;
  }

  function loop() {
    cancelAnimationFrame(raf);
    const s = session;
    if (!s || !playing) return;
    const dur = plan?.duration || o.getProject()?.duration || 0;
    const ready = feed(s);
    if (s.waiting && ready) {
      // Start or resume: the clock runs from here.
      s.waiting = false;
      if (!s.started) {
        s.started = true;
        s.ctxStart = s.ctx.currentTime;
        video.currentTime = s.t0;
      }
      s.ctx.resume().catch(() => {});
      video.play().catch(() => {});
      emit();
    } else if (!s.waiting && !ready) {
      s.waiting = true;
      s.ctx.suspend().catch(() => {});
      video.pause();
      emit();
      refresh();
    }
    const now = clock(s);
    t = Math.min(now, dur);
    if (!s.waiting) {
      // Picture follows sound.
      const d = video.currentTime - now;
      if (Math.abs(d) > 0.2) video.currentTime = now;
      else video.playbackRate = Math.min(1.1, Math.max(0.9, 1 - d * 0.5));
    }
    o.onTime?.(t);
    if (now >= dur - 1e-3) { pause(); o.onTime?.(dur); return; }
    if (performance.now() - planAt > 1500 && !planBusy) refresh();
    raf = requestAnimationFrame(loop);
  }

  /* ── controls ────────────────────────────────────────────── */

  async function play() {
    if (playing || !o.getProject()) return;
    const dur = o.getProject().duration || 0;
    if (t >= dur - 0.05) t = 0;
    playing = true;
    clearTimeout(fullTimer);
    await refresh();
    if (!playing || !plan) return;
    await startSession(t);
    emit();
  }

  function pause() {
    if (!playing) return;
    playing = false;
    if (session) t = Math.min(clock(), plan?.duration ?? clock());
    cancelAnimationFrame(raf);
    stopSession();
    emit();
    still(t);
    schedulePlan();
  }

  function seek(at, { scrub = false } = {}) {
    const dur = o.getProject()?.duration || 0;
    t = Math.max(0, Math.min(at, dur));
    if (playing) {
      startSession(t);
    } else {
      if (scrub) frame(t, false); else still(t);
      clearTimeout(planTimer);
      planTimer = setTimeout(refresh, 150);
    }
    o.onTime?.(t);
  }

  /** The project changed: new pieces, a new frame. */
  function changed() {
    bufs.clear();
    if (playing) { const at = clock(); playing = false; stopSession(); t = at; emit(); }
    still(t);
    refresh();
  }

  function resized() {
    if (!playing) still(t);
    clearTimeout(planTimer);
    planTimer = setTimeout(refresh, 200);
  }

  return {
    get t() { return t; },
    get playing() { return playing; },
    get codec() { return codec; },
    play, pause, seek, changed, resized, refresh,
    toggle() { if (playing) pause(); else play(); },
    destroy() {
      destroyed = true;
      playing = false;
      cancelAnimationFrame(raf);
      clearTimeout(planTimer);
      clearTimeout(fullTimer);
      stopSession();
      actx?.close().catch(() => {});
      if (lastUrl) URL.revokeObjectURL(lastUrl);
      video.remove();
      img.remove();
    },
  };
}
