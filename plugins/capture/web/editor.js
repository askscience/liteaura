import {
  element as h, toolbar, toolButton, button, menuSurface, menuItem,
  segmented, toggleRow, field, input, textarea, icon, emptyState, spinner, toast,
  notify, timeline, secondsScale, drawWaveform, formatTimecode, tabStrip, tab, snapTime, promptDialog,
} from '../../ui/index.js';
import { apiFetch } from '../../js/api.js';
import { t } from '../../js/i18n.js';
import { askInChat } from '../../js/textInput.js';
import { pickPaths } from '../../js/filePicker.js';
import { SHINY_FILE_MIME } from '../../js/files.js';
import { previewPlayer } from './preview.js';
import { renderClipInspector } from './inspector.js';

/**
 * capture/editor.js — the video editor.
 *
 * The project lives on the server (one JSON file); every change is an
 * operation sent to it (the same operations the AI uses), so the user and
 * the assistant always edit the same document. The window polls the
 * revision and reloads when the assistant saved something.
 *
 * The preview is rendered by the server with the export's own graph
 * (`preview.js` only plays the pieces), so what it shows is what the export
 * writes. The timeline has the cutting tools of a video editor: selection,
 * razor, ripple and roll edits, slip and slide, snapping, linked picture and
 * sound, In and Out points and the J/K/L keys. The Media panel holds what
 * was imported: drag an item onto any track (below the last one makes new
 * tracks), or put it at the playhead with `,` (insert) and `.` (overwrite).
 */

let root = null;
let project = null;
let tl = null;
let player = null;
let stageEl = null;
let statusEl = null;
let timeEl = null;
let rangeEl = null;
let playBtn = null;
let sideEl = null;
let sideTab = 'inspect';
let titleInput = null;
let clock = { t: 0 };
let pollTimer = 0;
let selectedId = null;
let summary = null;
const peaksCache = new Map();
let busy = false;
let lastRev = null;
let tool = 'select';
let snapOn = true;
let altDown = false;
let inPt = null;
let outPt = null;
let clipboard = [];
let reverseTimer = 0;
let sideTimer = 0;
const toolBtns = new Map();
let snapBtn = null;
let mediaSel = null;
let dragMedia = null;
// Where `,` (insert) and `.` (overwrite) put the selected media: the
// targeted video and audio tracks, else the first of each.
let targetV = null;
let targetA = null;
const MEDIA_MIME = 'application/x-capture-media';

const OVERLAY_TRACK_KINDS = new Set(['overlay', 'captions']);
const TRANS_KINDS = ['dissolve', 'dip_black', 'dip_white', 'wipe_left', 'wipe_right', 'wipe_up', 'wipe_down', 'slide_left', 'slide_right', 'slide_up', 'slide_down', 'push_left', 'push_right', 'circle_open', 'circle_close', 'zoom_in', 'radial', 'pixelize', 'blur'];
const TOOLS = [
  ['select', 'ui/cursor', 'v', () => t('plugin.capture.tool.select', null, 'Selection (V)')],
  ['razor', 'ui/scissors', 'c', () => t('plugin.capture.tool.razor', null, 'Razor (C): click to cut, Shift cuts every track')],
  ['ripple', 'ui/ripple', 'b', () => t('plugin.capture.tool.ripple', null, 'Ripple edit (B): trim and move what follows')],
  ['roll', 'ui/roll', 'n', () => t('plugin.capture.tool.roll', null, 'Rolling edit (N): move a cut between two clips')],
  ['slip', 'ui/slip', 'y', () => t('plugin.capture.tool.slip', null, 'Slip (Y): change what a clip shows, not where')],
  ['slide', 'ui/slide', 'u', () => t('plugin.capture.tool.slide', null, 'Slide (U): move a clip between its neighbours')],
];

/* ── server ─────────────────────────────────────────────────── */

async function load(id) {
  const r = await apiFetch(`/api/capture/projects/${encodeURIComponent(id)}`);
  project = r?.data || null;
  render();
}

async function send(body) {
  if (!project) return null;
  busy = true;
  try {
    const r = await apiFetch(`/api/capture/projects/${encodeURIComponent(project.id)}`, {
      method: 'PUT',
      body: JSON.stringify({ revision: project.revision, ...body }),
    });
    project = r?.data || project;
    render();
    return r?.data;
  } catch (e) {
    if (/conflict/i.test(e.message || '')) {
      await load(project.id);
      toast(t('plugin.capture.editor.reloaded', null, 'The project changed (the assistant edited it). Reloaded.'), { type: 'info' });
    } else {
      toast(e.message || String(e), { type: 'error' });
      render();
    }
    return null;
  } finally {
    busy = false;
  }
}

const ops = (list) => (list.length ? send({ ops: list }) : null);

function startPolling() {
  stopPolling();
  const tick = async () => {
    if (project && root?.isConnected && !busy && !document.hidden) {
      try {
        const r = await apiFetch(`/api/capture/projects/${encodeURIComponent(project.id)}`);
        if (r?.data && r.data.revision !== project.revision) {
          project = r.data;
          render();
        }
      } catch (_) { /* noop */ }
    }
    pollTimer = setTimeout(tick, 3000);
  };
  pollTimer = setTimeout(tick, 3000);
}

function stopPolling() {
  clearTimeout(pollTimer);
  pollTimer = 0;
}

/* ── helpers ────────────────────────────────────────────────── */

const media = (id) => project?.media?.find((m) => m.id === id);
const track = (id) => project?.tracks?.find((x) => x.id === id);
const clipOf = (id) => project?.clips?.find((x) => x.id === id);
const clipLen = (c) => (c.hold > 0 ? c.hold : Math.max(0, (c.out - c.in) / c.speed));
const fps = () => project?.fps || 30;
const visual = (m) => !!(m?.has_video || m?.kind === 'image');

/** Whether media `m` may land on track `tr` (picture on video, sound on audio). */
function mediaFits(m, tr) {
  if (!m || !tr || tr.locked) return false;
  if (tr.kind === 'video') return visual(m);
  return tr.kind === 'audio' && m.audio_tracks > 0;
}

/** The timeline's length, as the engine computes it (`Project::duration`,
 *  sent with every project). */
function duration() {
  return Number(project?.duration) || 0;
}

/** Clips moving with `id`: its linked partners (unless Alt is held). */
function linked(id) {
  const c = clipOf(id);
  if (!c?.link || altDown) return [];
  return project.clips.filter((x) => x.link === c.link && x.id !== id).map((x) => x.id);
}

function itemsFromProject() {
  const items = [];
  for (const c of project.clips) {
    const m = media(c.media);
    const tr = track(c.track);
    const marks = `${c.reverse ? ' ⟲' : ''}${c.hold > 0 ? ' ❄' : ''}${c.speed !== 1 ? ` · ${c.speed}×` : ''}`;
    items.push({
      id: c.id, track: c.track, start: c.at, end: c.at + clipLen(c),
      label: `${m?.label || ''}${marks}`,
      className: `capture-clip capture-clip--${tr?.kind || 'video'}${c.link && project.clips.some((x) => x.link === c.link && x.id !== c.id) ? ' is-linked' : ''}`,
      ghost: c.ghost, version: `${project.revision}`, kind: 'clip', locked: !!tr?.locked,
    });
  }
  for (const o of project.overlays) {
    items.push({ id: o.id, track: o.track, start: o.at, end: o.at + o.dur, label: o.name || t('plugin.capture.editor.graphic', null, 'Graphic'), className: 'capture-clip capture-clip--overlay', ghost: o.ghost, kind: 'overlay', locked: !!track(o.track)?.locked });
  }
  const capTrack = project.tracks.find((x) => x.kind === 'captions')?.id;
  if (capTrack) {
    for (const c of project.captions) items.push({ id: c.id, track: capTrack, start: c.at, end: c.at + c.dur, label: c.text, className: 'capture-clip capture-clip--caption', kind: 'caption' });
  }
  return items;
}

function cutMarks() {
  const out = [];
  for (const p of project?.proposals || []) {
    for (const op of p.ops) {
      if (op.op === 'cut_ranges') for (const [a, b] of op.ranges || []) out.push({ t: a, end: b, className: 'is-cut', label: p.summary });
    }
  }
  for (const m of project?.markers || []) out.push({ t: m.t, label: m.label });
  for (const x of project?.transitions || []) {
    const a = clipOf(x.a);
    if (!a || x.kind === 'crossfade') continue;
    const cut = a.at + clipLen(a);
    out.push({ t: cut - x.dur / 2, end: cut + x.dur / 2, className: 'is-transition', label: t(`plugin.capture.trans.${x.kind}`, null, x.kind.replace(/_/g, ' ')) });
  }
  if (inPt != null || outPt != null) {
    const a = inPt ?? 0;
    const b = outPt ?? duration();
    if (b > a) out.push({ t: a, end: b, className: 'is-range', label: t('plugin.capture.editor.range', null, 'In – Out') });
  }
  return out;
}

async function peaksFor(m, trackIdx) {
  const key = `${m.id}:${trackIdx}`;
  if (!peaksCache.has(key)) {
    peaksCache.set(key, apiFetch(`/api/capture/media/peaks?path=${encodeURIComponent(m.path)}&track=${trackIdx}`).then((r) => r?.data).catch(() => null));
  }
  return peaksCache.get(key);
}

function renderItem(body, item, { width }) {
  body.textContent = '';
  if (item.kind !== 'clip') return;
  const c = clipOf(item.id);
  const m = c && media(c.media);
  if (!m) return;
  const tr = track(c.track);
  if (tr?.kind === 'audio') {
    const cv = document.createElement('canvas');
    cv.className = 'capture-clip-wave';
    body.appendChild(cv);
    peaksFor(m, c.audio_track).then((peaks) => {
      if (peaks && cv.isConnected) drawWaveform(cv, { peaks, from: c.in, to: c.out, gain: c.volume || 1, alpha: 0.6 });
    });
  } else if (m.has_video || m.kind === 'image') {
    const strip = h('div', 'capture-clip-thumbs');
    const n = 12;
    const md = Math.max(0.1, m.duration || clipLen(c));
    strip.style.backgroundImage = `url("/api/capture/media/thumbs?path=${encodeURIComponent(m.path)}&n=${n}")`;
    // The strip covers the whole media: scale and shift it to this clip's part.
    const span = (c.out - c.in) / md;
    strip.style.backgroundSize = `${(100 / Math.max(0.01, span)).toFixed(2)}% 100%`;
    strip.style.backgroundPosition = `${span >= 0.999 ? 0 : ((c.in / md) / (1 - span)) * 100}% 0`;
    body.appendChild(strip);
    if (width < 40) strip.style.opacity = '0.5';
  }
  // Keyframes as diamonds along the clip.
  const len = clipLen(c);
  if (len > 0) {
    for (const k of c.keys || []) {
      const d = h('span', 'capture-key');
      d.style.left = `${(k.t / len) * 100}%`;
      d.title = `${k.prop} ${Number(k.v).toFixed(2)}`;
      body.appendChild(d);
    }
  }
}

/* ── timeline ───────────────────────────────────────────────── */

/** Where edges snap: the playhead, every clip edge but the moving ones,
 *  markers and the In and Out points. */
function snapPoints(exclude) {
  const pts = [clock.t, 0];
  const skip = new Set(exclude || []);
  for (const c of project?.clips || []) {
    if (skip.has(c.id)) continue;
    pts.push(c.at, c.at + clipLen(c));
  }
  for (const o of project?.overlays || []) if (!skip.has(o.id)) pts.push(o.at, o.at + o.dur);
  for (const m of project?.markers || []) pts.push(m.t);
  if (inPt != null) pts.push(inPt);
  if (outPt != null) pts.push(outPt);
  return pts;
}

function groupOf(id) {
  const ids = new Set(tl?.selected || []);
  ids.add(id);
  for (const x of [...ids]) for (const l of linked(x)) ids.add(l);
  ids.delete(id);
  return [...ids];
}

function buildTimeline() {
  tl = timeline({
    className: 'capture-timeline',
    zoom: 40, minZoom: 1, maxZoom: 600, headWidth: window.matchMedia?.('(max-width: 700px)').matches ? 132 : 220,
    makeScale: (z) => secondsScale({ pps: z }),
    tracks: [],
    items: [],
    renderItem,
    markers: cutMarks,
    renderHead: (tr) => trackHead(tr),
    mode: () => (tool === 'razor' || tool === 'slip' || tool === 'slide' ? tool : 'select'),
    groupOf,
    snap: (tt, it) => {
      if (!snapOn) return tt;
      const ex = it ? [it.id, ...groupOf(it.id)] : [];
      return snapTime(tt, snapPoints(ex), 8 / (tl?.zoom || 40));
    },
    onSelect: (id) => { selectedId = id; if (id) sideTab = 'inspect'; renderSide(); },
    onSeek: (tt) => seek(tt),
    newTrackLabel: t('plugin.capture.media.newTrack', null, 'Drop here for new tracks'),
    acceptDrop: (e, trackId) => {
      const types = [...(e.dataTransfer?.types || [])];
      if (types.includes(MEDIA_MIME)) return trackId == null || mediaFits(media(dragMedia), track(trackId));
      if (types.includes(SHINY_FILE_MIME)) { const tr = track(trackId); return trackId == null || (!!tr && !tr.locked && (tr.kind === 'video' || tr.kind === 'audio')); }
      return false;
    },
    onDrop: (d) => dropOnTimeline(d),
    canDrop: (item, trackId) => {
      const from = track(item.track)?.kind;
      const to = track(trackId);
      return from === to?.kind && !to?.locked;
    },
    minStart: (item, d) => {
      if (item.kind !== 'clip') return 0;
      const c = clipOf(item.id);
      if (c.hold > 0 || media(c.media)?.kind === 'image') return 0;
      return Math.max(0, d.start - (c.reverse ? (media(c.media).duration - c.out) : c.in) / c.speed);
    },
    maxEnd: (item, d) => {
      if (item.kind !== 'clip') return Infinity;
      const c = clipOf(item.id);
      const m = media(c.media);
      if (!m || m.kind === 'image' || c.hold > 0) return Infinity;
      return d.start + ((c.reverse ? c.out : m.duration - c.in)) / c.speed;
    },
    onMove: (id, { start, track: tr, delta, group }) => moveItems(id, start, tr, delta, group),
    onTrim: (id, info) => trimItem(id, info),
    onRazor: (id, tt, e) => {
      if (e?.shiftKey) ops([{ op: 'razor', t: tt }]);
      else if (clipOf(id)) ops([{ op: 'split_clip', clip: id, t: tt, ...(altDown ? { alone: true } : {}) }]);
    },
    onSlip: (id, { delta }) => {
      const c = clipOf(id);
      if (c && Math.abs(delta) > 1e-3) ops([{ op: 'slip', clip: id, delta: -delta * c.speed }]);
    },
    onSlide: (id, { delta }) => {
      if (clipOf(id) && Math.abs(delta) > 1e-3) ops([{ op: 'slide', clip: id, delta }]);
    },
    contextMenu: (id, e) => clipMenu(id, e),
    onKey: (e) => onKey(e),
  });
  return tl.el;
}

function moveItems(id, start, trackId, delta, group) {
  const list = [];
  const seen = new Set();
  const add = (iid, at, extra = {}) => {
    const c = clipOf(iid);
    if (c) {
      const k = c.link && !altDown ? c.link : c.id;
      if (seen.has(k)) return;
      seen.add(k);
      list.push({ op: 'move_clip', clip: iid, at, ...extra, ...(altDown ? { alone: true } : {}) });
      return;
    }
    const o = project.overlays.find((x) => x.id === iid);
    if (o) { list.push({ op: 'update_overlay', id: iid, at }); return; }
    const cap = project.captions.find((x) => x.id === iid);
    if (cap) list.push({ op: 'update_caption', id: iid, at });
  };
  const c = clipOf(id);
  add(id, start, c && trackId !== c.track ? { track: trackId } : {});
  for (const g of group || []) {
    const gc = clipOf(g);
    const base = gc ? gc.at : (project.overlays.find((x) => x.id === g)?.at ?? project.captions.find((x) => x.id === g)?.at);
    if (base != null) add(g, Math.max(0, base + delta));
  }
  ops(list);
}

function trimItem(id, { start, end, edge, from }) {
  const c = clipOf(id);
  if (c) {
    const alone = altDown ? { alone: true } : {};
    if (tool === 'ripple') {
      ops([{ op: 'ripple_trim', clip: id, edge: edge === 'start' ? 'in' : 'out', t: edge === 'start' ? start : end, ...alone }]);
    } else if (tool === 'roll') {
      if (edge === 'end') ops([{ op: 'roll', clip: id, t: end, ...alone }]);
      else {
        const prev = project.clips.find((x) => x.track === c.track && !x.ghost && Math.abs(x.at + clipLen(x) - c.at) < 0.02);
        if (prev) ops([{ op: 'roll', clip: prev.id, t: start, ...alone }]);
        else render();
      }
    } else if (edge === 'start') {
      ops([{ op: 'trim_clip', clip: id, at: start, in: c.in + (start - from.start) * c.speed, ...alone }]);
    } else {
      ops([{ op: 'trim_clip', clip: id, out: c.in + (end - c.at) * c.speed, ...alone }]);
    }
    return;
  }
  if (project.overlays.some((x) => x.id === id)) ops([{ op: 'update_overlay', id, at: start, dur: end - start }]);
  else ops([{ op: 'update_caption', id, at: start, dur: end - start }]);
}

function trackHead(tr) {
  const box = h('div', 'capture-track-head');
  const kindIcon = tr.kind === 'audio' ? 'ui/volume' : tr.kind === 'overlay' ? 'ui/magic-wand' : tr.kind === 'captions' ? 'ui/type' : 'ui/video';
  if (tr.kind === 'video' || tr.kind === 'audio') {
    // The kind icon targets the track for `,` and `.` (Premiere's track targeting).
    const on = (tr.kind === 'video' ? targetV : targetA) === tr.id;
    const b = toolButton(kindIcon, t('plugin.capture.track.target', null, 'Target for insert (,) and overwrite (.)'), () => {
      if (tr.kind === 'video') targetV = on ? null : tr.id;
      else targetA = on ? null : tr.id;
      render();
    });
    b.classList.add('capture-track-target');
    b.classList.toggle('is-on', on);
    b.setAttribute('aria-pressed', String(on));
    box.appendChild(b);
  } else {
    box.appendChild(icon(kindIcon, { size: 14 }));
  }
  const name = h('span', 'capture-track-name', tr.label);
  name.title = t('plugin.capture.track.rename', null, 'Double-click to rename');
  name.addEventListener('dblclick', async () => {
    const v = await promptDialog(t('plugin.capture.track.name', null, 'Track name'), tr.label);
    if (v && v.trim()) ops([{ op: 'set_track', track: tr.id, name: v.trim() }]);
  });
  box.appendChild(name);
  const flag = (ic, label, on, patch) => {
    const b = toolButton(ic, label, () => ops([{ op: 'set_track', track: tr.id, ...patch }]));
    b.setAttribute('aria-pressed', String(!!on));
    b.classList.toggle('is-on', !!on);
    box.appendChild(b);
  };
  if (tr.kind === 'audio') {
    flag(tr.muted ? 'ui/mic-off' : 'ui/volume', t('plugin.capture.editor.mute', null, 'Mute'), tr.muted, { muted: !tr.muted });
    flag('hud/headphones', t('plugin.capture.track.solo', null, 'Solo'), tr.solo, { solo: !tr.solo });
  } else if (tr.kind !== 'captions') {
    flag(tr.hidden ? 'ui/incognito' : 'ui/eye', t('plugin.capture.editor.hide', null, 'Hide'), tr.hidden, { hidden: !tr.hidden });
  }
  if (tr.kind !== 'captions') flag(tr.locked ? 'ui/lock' : 'ui/unlock', t('plugin.capture.track.lock', null, 'Lock'), tr.locked, { locked: !tr.locked });
  box.addEventListener('contextmenu', (e) => { e.preventDefault(); trackMenu(tr, e); });
  return box;
}

/** The bottom edge a menu may reach: the viewport, or the top of a dock or
 * bar laid over the bottom of the screen, whichever is higher. */
function menuFloor() {
  let floor = window.innerHeight;
  for (const id of ['hud-dock', 'hud-top']) {
    const r = document.getElementById(id)?.getBoundingClientRect();
    if (!r || r.height === 0 || r.width === 0) continue;
    if (r.top > window.innerHeight / 2 && r.top < floor) floor = r.top;
  }
  return floor;
}

/** Open a menu at the pointer, kept on screen: it flips above the pointer
 * when it does not fit below, and scrolls when it fits neither way. */
function placeAtPointer(el, x, y) {
  const pad = 8;
  const floor = menuFloor() - pad;
  const w = el.offsetWidth;
  const below = floor - y;
  const above = y - pad;
  const h = el.offsetHeight;
  let top = y;
  if (h > below) {
    if (above > below) top = Math.max(pad, y - Math.min(h, above));
    el.style.maxHeight = `${Math.max(120, Math.max(above, below))}px`;
    el.style.overflowY = 'auto';
    if (top + Math.min(h, el.offsetHeight) > floor) top = Math.max(pad, floor - el.offsetHeight);
  }
  el.style.left = `${Math.max(pad, Math.min(x, window.innerWidth - w - pad))}px`;
  el.style.top = `${top}px`;
}

function popMenu(e, entries) {
  const surface = menuSurface({ className: 'capture-menu', onEscape: () => surface.remove() });
  for (const en of entries) {
    if (!en) continue;
    surface.appendChild(menuItem({ label: en[0], disabled: !!en[2], onClick: () => { surface.remove(); en[1](); } }));
  }
  surface.classList.remove('hidden');
  document.body.appendChild(surface);
  placeAtPointer(surface, e.clientX, e.clientY);
  surface.focusFirst?.();
  setTimeout(() => document.addEventListener('pointerdown', function off(ev) {
    if (!surface.contains(ev.target)) { surface.remove(); document.removeEventListener('pointerdown', off, true); }
  }, true));
}

function trackMenu(tr, e) {
  const idx = project.tracks.findIndex((x) => x.id === tr.id);
  popMenu(e, [
    [t('plugin.capture.track.addVideo', null, 'Add a video track'), () => ops([{ op: 'add_track', kind: 'video' }])],
    [t('plugin.capture.track.addAudio', null, 'Add an audio track'), () => ops([{ op: 'add_track', kind: 'audio' }])],
    [t('plugin.capture.track.up', null, 'Move up'), () => ops([{ op: 'move_track', track: tr.id, index: idx - 1 }]), idx <= 0],
    [t('plugin.capture.track.down', null, 'Move down'), () => ops([{ op: 'move_track', track: tr.id, index: idx + 1 }]), idx >= project.tracks.length - 1],
    tr.kind !== 'captions' ? [t('plugin.capture.track.delete', null, 'Delete the track'), () => ops([{ op: 'delete_track', track: tr.id }])] : null,
  ]);
}

function clipMenu(id, e) {
  const item = itemsFromProject().find((x) => x.id === id);
  if (item?.kind !== 'clip') {
    popMenu(e, [[t('plugin.capture.editor.delete', null, 'Delete'), () => deleteItem(id)]]);
    return;
  }
  const c = clipOf(id);
  const sel = (tl?.selected || []).filter((x) => clipOf(x));
  const many = sel.length > 1 ? sel : [id];
  const isLinked = linked(id).length > 0 || (c.link && project.clips.some((x) => x.link === c.link && x.id !== id));
  const video = track(c.track)?.kind === 'video';
  popMenu(e, [
    [t('plugin.capture.editor.split', null, 'Split at the playhead'), () => splitAtPlayhead(id)],
    [t('plugin.capture.menu.rippleDelete', null, 'Ripple delete'), () => ops([{ op: 'ripple_delete', clips: many }])],
    isLinked
      ? [t('plugin.capture.insp.unlink', null, 'Unlink picture and sound'), () => ops([{ op: 'unlink', clips: many }])]
      : (many.length > 1 ? [t('plugin.capture.menu.link', null, 'Link'), () => ops([{ op: 'link', clips: many }])] : null),
    c.hold <= 0 ? [c.reverse ? t('plugin.capture.menu.forward', null, 'Play forwards') : t('plugin.capture.insp.reverse', null, 'Play backwards'), () => ops([{ op: 'set_clip', clip: id, reverse: !c.reverse }])] : null,
    video && c.hold <= 0 ? [t('plugin.capture.insp.freezeAdd', null, 'Freeze frame at the playhead'), () => ops([{ op: 'freeze_frame', clip: id, t: clock.t, dur: 2 }])] : null,
    video ? [t('plugin.capture.menu.transition', null, 'Dissolve at the nearest cut'), () => transitionNear(id)] : null,
    [t('plugin.capture.insp.normalize', null, 'Normalize loudness'), () => ops([{ op: 'normalize', clips: many }])],
    [t('plugin.capture.insp.duplicate', null, 'Duplicate'), () => ops([{ op: 'duplicate', clips: many }])],
    [t('plugin.capture.editor.speed2', null, 'Speed 2×'), () => ops([{ op: 'set_clip', clip: id, speed: 2 }])],
    [t('plugin.capture.editor.speed1', null, 'Normal speed'), () => ops([{ op: 'set_clip', clip: id, speed: 1 }])],
    [t('plugin.capture.editor.delete', null, 'Delete'), () => deleteItem(id)],
  ]);
}

/** A default transition on the cut of `id` nearest the playhead. */
function transitionNear(id) {
  let c = id ? clipOf(id) : null;
  if (!c) {
    // The clip under the playhead on the top video track.
    const vids = project.tracks.filter((x) => x.kind === 'video' && !x.locked).map((x) => x.id).reverse();
    for (const tid of vids) {
      c = project.clips.find((x) => x.track === tid && !x.ghost && clock.t >= x.at - 0.5 && clock.t <= x.at + clipLen(x) + 0.5);
      if (c) break;
    }
  }
  if (!c) return;
  // The nearer edge that has a clip on the other side.
  const near = (x) => project.clips.some((o) => o.track === c.track && o.id !== c.id && !o.ghost && Math.abs(x - (x === c.at ? o.at + clipLen(o) : o.at)) < 0.02);
  const edges = [['in', c.at], ['out', c.at + clipLen(c)]]
    .filter(([, x]) => near(x))
    .sort((a, b) => Math.abs(clock.t - a[1]) - Math.abs(clock.t - b[1]));
  if (!edges.length) {
    toast(t('plugin.capture.editor.noCut', null, 'No cut next to this clip'), { type: 'info' });
    return;
  }
  ops([{ op: 'add_transition', clip: c.id, edge: edges[0][0], kind: 'dissolve', dur: 1 }]);
}

function deleteItem(id) {
  const ids = (tl?.selected?.length ? tl.selected : [id]).filter(Boolean);
  if (id && !ids.includes(id)) ids.push(id);
  const list = [];
  const clips = ids.filter((x) => clipOf(x));
  if (clips.length) list.push({ op: 'delete_clip', clips });
  for (const x of ids) {
    if (project.overlays.some((o) => o.id === x)) list.push({ op: 'delete_overlay', id: x });
    else if (project.captions.some((c) => c.id === x)) list.push({ op: 'delete_caption', id: x });
  }
  ops(list);
  selectedId = null;
  tl?.select([]);
}

function splitAtPlayhead(id) {
  const target = id || selectedId;
  const list = target ? [target] : project.clips.filter((c) => clock.t > c.at && clock.t < c.at + clipLen(c)).map((c) => c.id);
  const valid = list.filter((cid) => {
    const c = clipOf(cid);
    return c && clock.t > c.at + 0.05 && clock.t < c.at + clipLen(c) - 0.05;
  });
  if (!valid.length) return;
  // Linked partners split with their clip: one operation per link.
  const seen = new Set();
  const once = valid.filter((cid) => { const k = clipOf(cid).link || cid; if (seen.has(k)) return false; seen.add(k); return true; });
  ops(once.map((cid) => ({ op: 'split_clip', clip: cid, t: clock.t })));
}

/** Edit points (clip starts and ends) for Up and Down. */
function editPoints() {
  const s = new Set([0, duration()]);
  for (const c of project?.clips || []) { s.add(+c.at.toFixed(4)); s.add(+(c.at + clipLen(c)).toFixed(4)); }
  return [...s].sort((a, b) => a - b);
}

function setTool(next) {
  tool = next;
  for (const [id, b] of toolBtns) { b.setAttribute('aria-pressed', String(id === tool)); b.classList.toggle('is-on', id === tool); }
  tl?.el.setAttribute('data-tool', tool);
}

function reverseShuttle() {
  // J: back through the timeline at real speed, frame by frame.
  if (reverseTimer) return;
  player?.pause();
  let last = performance.now();
  reverseTimer = setInterval(() => {
    const now = performance.now();
    const at = clock.t - (now - last) / 1000;
    last = now;
    if (at <= 0) { stopShuttle(); seek(0); return; }
    seek(at);
  }, 100);
}

function stopShuttle() {
  clearInterval(reverseTimer);
  reverseTimer = 0;
}

function copySelection() {
  clipboard = (tl?.selected || []).filter((x) => clipOf(x));
}

function onKey(e) {
  if (e.target.closest('input, textarea, [contenteditable]')) return;
  const k = e.key.toLowerCase();
  const mod = e.ctrlKey || e.metaKey;
  if (k === ' ') { e.preventDefault(); stopShuttle(); player?.toggle(); }
  else if (k === 'k' && mod) { e.preventDefault(); ops([{ op: 'razor', t: clock.t }]); }
  else if (k === 'k') { e.preventDefault(); stopShuttle(); player?.pause(); }
  else if (k === 'l' && !mod) { e.preventDefault(); stopShuttle(); player?.play(); }
  else if (k === 'j' && !mod) { e.preventDefault(); reverseShuttle(); }
  else if (k === 'i' && !mod) { e.preventDefault(); inPt = clock.t; if (outPt != null && outPt <= inPt) outPt = null; renderRange(); }
  else if (k === 'o' && !mod) { e.preventDefault(); outPt = clock.t; if (inPt != null && inPt >= outPt) inPt = null; renderRange(); }
  else if (k === 'x' && e.altKey) { e.preventDefault(); inPt = null; outPt = null; renderRange(); }
  else if (k === 's' && !mod) { e.preventDefault(); splitAtPlayhead(); }
  else if (k === 'c' && mod) { e.preventDefault(); copySelection(); }
  else if (k === 'v' && mod) { e.preventDefault(); if (clipboard.length) ops([{ op: 'duplicate', clips: clipboard, at: clock.t }]); }
  else if (k === 'd' && mod) { e.preventDefault(); transitionNear(selectedId); }
  else if (k === 'z' && mod) { e.preventDefault(); undo(); }
  else if (k === ',' && !mod) { e.preventDefault(); placeAtPlayhead('insert'); }
  else if (k === '.' && !mod) { e.preventDefault(); placeAtPlayhead('overwrite'); }
  else if (!mod && !e.altKey && TOOLS.some((x) => x[2] === k)) { e.preventDefault(); setTool(TOOLS.find((x) => x[2] === k)[0]); }
  else if (k === 'delete' || k === 'backspace') {
    const sel = tl?.selected || [];
    if (!sel.length) return;
    e.preventDefault();
    if (e.shiftKey) ops([{ op: 'ripple_delete', clips: sel.filter((x) => clipOf(x)) }]);
    else deleteItem(sel[0]);
  }
  else if (k === 'arrowleft') { e.preventDefault(); seek(clock.t - (e.shiftKey ? 5 : 1 / fps())); }
  else if (k === 'arrowright') { e.preventDefault(); seek(clock.t + (e.shiftKey ? 5 : 1 / fps())); }
  else if (k === 'arrowup') { e.preventDefault(); const p = editPoints().filter((x) => x < clock.t - 1e-3).pop(); if (p != null) seek(p); }
  else if (k === 'arrowdown') { e.preventDefault(); const p = editPoints().find((x) => x > clock.t + 1e-3); if (p != null) seek(p); }
  else if (k === 'home') { e.preventDefault(); seek(0); }
  else if (k === 'end') { e.preventDefault(); seek(duration()); }
}

function trackAlt(e) {
  altDown = e.altKey;
  if (e.type === 'keyup' && e.key.toLowerCase() === 'j') stopShuttle();
}

/* ── preview ────────────────────────────────────────────────── */

function buildStage() {
  const wrap = h('section', 'capture-ed-stage');
  stageEl = h('div', 'capture-ed-canvas');
  statusEl = h('div', 'capture-pv-status');
  statusEl.hidden = true;
  stageEl.append(statusEl);
  const transport = h('div', 'capture-ed-transport');
  playBtn = toolButton('ui/play', t('plugin.capture.editor.play', null, 'Play'), () => { stopShuttle(); player?.toggle(); });
  timeEl = h('span', 'capture-ed-time', '0:00.0');
  rangeEl = h('span', 'capture-ed-range');
  const fit = toolButton('ui/expand', t('plugin.capture.editor.fit', null, 'Fit the timeline'), () => tl?.zoomToFit());
  const prev = toolButton('ui/skip-previous', t('plugin.capture.editor.prevEdit', null, 'Previous edit (Up)'), () => { const p = editPoints().filter((x) => x < clock.t - 1e-3).pop(); if (p != null) seek(p); });
  const next = toolButton('ui/skip-next', t('plugin.capture.editor.nextEdit', null, 'Next edit (Down)'), () => { const p = editPoints().find((x) => x > clock.t + 1e-3); if (p != null) seek(p); });
  const markIn = toolButton('ui/ramp-left', t('plugin.capture.editor.markIn', null, 'Mark In (I)'), () => { inPt = clock.t; if (outPt != null && outPt <= inPt) outPt = null; renderRange(); });
  const markOut = toolButton('ui/ramp-right', t('plugin.capture.editor.markOut', null, 'Mark Out (O)'), () => { outPt = clock.t; if (inPt != null && inPt >= outPt) inPt = null; renderRange(); });
  transport.append(prev, playBtn, next, timeEl, markIn, markOut, rangeEl, h('span', 'capture-bar-spacer'), fit);
  wrap.append(stageEl, transport);
  const ro = new ResizeObserver(() => { fitStage(); player?.resized(); });
  ro.observe(wrap);
  return wrap;
}

function renderRange() {
  if (!rangeEl) return;
  rangeEl.textContent = '';
  if (inPt == null && outPt == null) { tl?.render(); return; }
  rangeEl.append(h('span', '', `${formatTimecode(inPt ?? 0, 1)} – ${formatTimecode(outPt ?? duration(), 1)}`),
    toolButton('ui/close', t('plugin.capture.editor.clearRange', null, 'Clear In and Out (Alt+X)'), () => { inPt = null; outPt = null; renderRange(); }));
  tl?.render();
}

function fitStage() {
  if (!stageEl || !project) return;
  const box = stageEl.parentElement.getBoundingClientRect();
  const aw = Math.max(80, box.width - 16);
  const ah = Math.max(60, box.height - 56);
  const ratio = project.width / project.height;
  let w = aw;
  let hh = w / ratio;
  if (hh > ah) { hh = ah; w = hh * ratio; }
  stageEl.style.width = `${Math.round(w)}px`;
  stageEl.style.height = `${Math.round(hh)}px`;
}

function onTime(tt) {
  clock.t = tt;
  tl?.setPlayhead(tt, { follow: !!player?.playing });
  if (timeEl) timeEl.textContent = formatTimecode(tt, 1);
  // The inspector's key diamonds depend on the playhead.
  if (!player?.playing && selectedId && sideTab === 'inspect') {
    clearTimeout(sideTimer);
    sideTimer = setTimeout(() => { if (!sideEl?.contains(document.activeElement)) renderSide(); }, 250);
  }
}

let lastError = '';
function onState(s) {
  if (!playBtn) return;
  playBtn.querySelector('.ui-icon')?.replaceWith(icon(s.playing ? 'ui/pause' : 'ui/play', { size: 16 }));
  statusEl.hidden = !(s.playing && s.waiting);
  statusEl.textContent = '';
  if (!statusEl.hidden) statusEl.append(spinner(), h('span', '', t('plugin.capture.preview.rendering', null, 'Rendering…')));
  if (s.error && s.error !== lastError) {
    lastError = s.error;
    toast(t('plugin.capture.preview.failed', { error: s.error }, `Preview: ${s.error}`), { type: 'error', duration: 7000 });
  }
}

function seek(tt) {
  player?.seek(tt);
}

/* ── side panel: inspector, text, AI ────────────────────────── */

function buildSide() {
  sideEl = h('aside', 'capture-ed-side');
  return sideEl;
}

function renderSide() {
  if (!sideEl || !project) return;
  const scroll = sideEl.querySelector('.capture-ed-side-body')?.scrollTop || 0;
  sideEl.textContent = '';
  const strip = tabStrip({ label: t('plugin.capture.editor.panels', null, 'Panels'), className: 'capture-ed-tabs', windowBar: false });
  for (const [id, label] of [['media', t('plugin.capture.editor.media', null, 'Media')], ['inspect', t('plugin.capture.editor.inspect', null, 'Clip')], ['text', t('plugin.capture.editor.text', null, 'Text')], ['ai', t('plugin.capture.editor.ai', null, 'AI')]]) {
    strip.appendChild(tab({ label, active: sideTab === id, onSelect: () => { sideTab = id; renderSide(); } }));
  }
  const pending = project.proposals?.length || 0;
  if (pending) strip.lastChild.dataset.badge = String(pending);
  const body = h('div', 'capture-ed-side-body');
  sideEl.append(strip, body);
  if (sideTab === 'inspect') renderInspector(body);
  else if (sideTab === 'media') renderMedia(body);
  else if (sideTab === 'text') renderText(body);
  else renderAI(body);
  if (sideTab === 'inspect' || sideTab === 'media') body.scrollTop = scroll;
}

function renderInspector(body) {
  const item = selectedId && itemsFromProject().find((x) => x.id === selectedId);
  if (!item) {
    body.appendChild(emptyState({ icon: 'ui/properties', title: t('plugin.capture.editor.noSelection', null, 'Select a clip'), body: t('plugin.capture.editor.noSelectionHint', null, 'Speed, volume, fades and placement show here.') }));
    return;
  }
  if (item.kind === 'clip') {
    renderClipInspector(body, { project, clip: clipOf(item.id), t: clock.t, ops, split: splitAtPlayhead, remove: deleteItem, kinds: TRANS_KINDS });
  } else if (item.kind === 'overlay') {
    const o = project.overlays.find((x) => x.id === item.id);
    const name = input({ value: o.name || '' });
    name.addEventListener('change', () => ops([{ op: 'update_overlay', id: o.id, name: name.value }]));
    const code = textarea({ value: o.html });
    code.classList.add('capture-code');
    code.spellcheck = false;
    const apply = button({ icon: 'ui/check', label: t('plugin.capture.editor.applyHtml', null, 'Apply HTML'), size: 'sm', onClick: () => ops([{ op: 'update_overlay', id: o.id, html: code.value }]) });
    const ask = input({ placeholder: t('plugin.capture.editor.askGraphic', null, 'Ask the AI to change this graphic…') });
    ask.addEventListener('keydown', (e) => {
      if (e.key !== 'Enter' || !ask.value.trim()) return;
      askInChat(t('plugin.capture.ai.changeGraphic', { name: o.name || o.id, id: o.id, project: project.id, text: ask.value.trim() },
        `In the Capture project ${project.id}, change the graphic "${o.name || o.id}" (id ${o.id}): ${ask.value.trim()}`));
      ask.value = '';
    });
    body.append(field({ label: t('plugin.capture.editor.name', null, 'Name'), control: name }), ask, field({ label: 'HTML', control: code }), apply);
    if (o.ghost) body.prepend(h('p', 'capture-hint', t('plugin.capture.editor.ghostHint', null, 'Proposed by the AI: accept it in the AI panel.')));
  } else {
    const c = project.captions.find((x) => x.id === item.id);
    const text = textarea({ value: c.text });
    text.addEventListener('change', () => ops([{ op: 'update_caption', id: c.id, text: text.value }]));
    body.append(field({ label: t('plugin.capture.editor.caption', null, 'Caption'), control: text }));
  }
}

async function renderText(body) {
  body.appendChild(spinner());
  try {
    summary = (await apiFetch(`/api/capture/projects/${encodeURIComponent(project.id)}/summary`))?.data || null;
  } catch (_) { summary = null; }
  body.textContent = '';
  const segs = summary?.timeline_transcript || [];
  const running = (summary?.transcribing || []).filter((s) => s.state?.state === 'running');
  if (!segs.length) {
    const failed = (summary?.transcribing || []).find((s) => s.state?.state === 'failed');
    body.append(emptyState({
      icon: 'ui/type',
      title: running.length ? t('plugin.capture.text.running', null, 'Transcribing…') : t('plugin.capture.text.none', null, 'No transcript yet'),
      body: failed ? failed.state.error : t('plugin.capture.text.hint', null, 'Transcribe the voice to edit the video by editing its text, and to let the AI follow what you say.'),
    }));
    if (!running.length) {
      body.append(button({ icon: 'ui/type', label: t('plugin.capture.text.transcribe', null, 'Transcribe'), size: 'sm', onClick: async () => {
        await apiFetch(`/api/capture/projects/${encodeURIComponent(project.id)}/transcribe`, { method: 'POST', body: '{}' }).catch((e) => toast(e.message, { type: 'error' }));
        renderSide();
      } }));
    } else {
      setTimeout(() => { if (sideTab === 'text') renderSide(); }, 3000);
    }
    return;
  }
  const chosen = new Set();
  const list = h('div', 'capture-transcript');
  const cut = button({ icon: 'ui/scissors', label: t('plugin.capture.text.cut', null, 'Cut the selected lines'), size: 'sm', variant: 'ghost', onClick: () => {
    const ranges = segs.filter((s) => chosen.has(s[0])).map((s) => [s[1], s[2]]);
    if (ranges.length) ops([{ op: 'cut_ranges', ranges }]);
  } });
  cut.disabled = true;
  for (const s of segs) {
    const row = h('div', 'capture-line');
    const time = h('button', 'capture-line-time', formatTimecode(s[1]));
    time.addEventListener('click', () => seek(s[1]));
    const txt = h('span', 'capture-line-text', s[3]);
    row.append(time, txt);
    row.addEventListener('click', (e) => {
      if (e.target === time) return;
      if (chosen.has(s[0])) chosen.delete(s[0]); else chosen.add(s[0]);
      row.classList.toggle('is-chosen', chosen.has(s[0]));
      cut.disabled = !chosen.size;
    });
    list.appendChild(row);
  }
  body.append(h('p', 'capture-hint', t('plugin.capture.text.how', null, 'Click lines to select them, then cut: the video follows the text.')), cut, list);
}

const GOALS = ['tutorial', 'vlog', 'short', 'clean'];

function renderAI(body) {
  // Proposals.
  const props = project.proposals || [];
  if (props.length) {
    body.append(h('h3', 'capture-ed-h', t('plugin.capture.ai.proposals', null, 'Proposals')));
    for (const p of props) {
      const card = h('div', 'capture-proposal');
      card.append(h('p', 'capture-proposal-text', p.summary || t('plugin.capture.ai.untitled', null, 'Proposal')),
        h('span', 'capture-hint', t('plugin.capture.ai.ops', { n: p.ops.length }, `${p.ops.length} changes`)));
      const refine = input({ placeholder: t('plugin.capture.ai.refinePh', null, 'Refine: shorter, warmer colours, from the left…') });
      refine.addEventListener('keydown', (e) => {
        if (e.key !== 'Enter' || !refine.value.trim()) return;
        askInChat(t('plugin.capture.ai.refine', { id: p.id, project: project.id, text: refine.value.trim() },
          `Refine proposal ${p.id} of the Capture project ${project.id}: ${refine.value.trim()}`));
        refine.value = '';
      });
      const row = h('div', 'capture-ed-actions');
      row.append(
        button({ icon: 'ui/check', label: t('plugin.capture.ai.accept', null, 'Accept'), size: 'sm', onClick: () => send({ accept: p.id }) }),
        button({ icon: 'ui/close', label: t('plugin.capture.ai.reject', null, 'Reject'), size: 'sm', variant: 'ghost', onClick: () => send({ reject: p.id }) }),
      );
      card.append(row, refine);
      body.append(card);
    }
  }
  // Ask.
  const ask = textarea({ placeholder: t('plugin.capture.ai.askPh', null, 'Tell the AI what to do: "remove the part where I look for the file", "an animated title at the start", "speed up the installation 4×"…') });
  ask.rows = 3;
  const send1 = button({ icon: 'ui/send', label: t('plugin.capture.ai.send', null, 'Ask'), size: 'sm', onClick: () => {
    const text = ask.value.trim();
    if (!text) return;
    askInChat(t('plugin.capture.ai.request', { project: project.id, title: project.title, text }, `Capture project "${project.title}" (id ${project.id}): ${text}`));
    ask.value = '';
  } });
  body.append(h('h3', 'capture-ed-h', t('plugin.capture.ai.ask', null, 'Ask the AI')), ask, send1);

  // Edit everything.
  let goal = 'tutorial';
  const goals = segmented({
    label: t('plugin.capture.ai.goal', null, 'Goal'),
    value: goal,
    options: GOALS.map((g) => ({ value: g, label: t(`plugin.capture.ai.goal.${g}`, null, g) })),
    onChange: (v) => { goal = v; },
  });
  const guide = textarea({ placeholder: t('plugin.capture.ai.guidePh', null, 'Guidelines (optional): pace, tone, what to keep…') });
  guide.rows = 2;
  const all = button({ icon: 'ui/magic-wand', label: t('plugin.capture.ai.editAll', null, 'Edit everything'), size: 'sm', onClick: () => {
    const g = t(`plugin.capture.ai.goal.${goal}`, null, goal);
    askInChat(t('plugin.capture.ai.editAllMsg', { project: project.id, title: project.title, goal: g, guide: guide.value.trim() || '-' },
      `Edit everything in the Capture project "${project.title}" (id ${project.id}). Goal: ${g}. Guidelines: ${guide.value.trim() || '-'}. Work in passes with capture_edit and tell me what you did.`));
  } });
  body.append(h('h3', 'capture-ed-h', t('plugin.capture.ai.editAllTitle', null, 'Edit everything')), goals, guide, all);

  // Style.
  const st = project.style || {};
  body.append(h('h3', 'capture-ed-h', t('plugin.capture.ai.style', null, 'Graphics style')));
  if (st.guide) body.append(h('p', 'capture-style-guide', st.guide));
  else body.append(h('p', 'capture-hint', t('plugin.capture.ai.styleEmpty', null, 'The AI writes the style after the first graphic you keep, then every graphic follows it.')));
  const user = textarea({ value: st.user || '', placeholder: t('plugin.capture.ai.stylePh', null, 'Your guidelines for every graphic: colours, fonts, mood…') });
  user.rows = 2;
  user.addEventListener('change', () => ops([{ op: 'set_style_user', user: user.value }]));
  const lock = toggleRow({ label: t('plugin.capture.ai.lock', null, 'Keep this style'), checked: !!st.locked, onChange: (v) => ops([{ op: 'set_style_user', locked: v }]) });
  const fresh = button({ icon: 'ui/refresh', label: t('plugin.capture.ai.newStyle', null, 'Something completely different'), variant: 'ghost', size: 'sm', onClick: () => {
    askInChat(t('plugin.capture.ai.newStyleMsg', { project: project.id }, `For the Capture project ${project.id}, design a completely different graphics style, write it with capture_style and propose one graphic in it.`));
  } });
  body.append(user, lock, fresh);
}

/* ── bar ────────────────────────────────────────────────────── */

async function undo() {
  const v = project?.versions?.[0];
  if (!v) return;
  await send({ restore: v });
}

/** Import files. An empty project gets them in a row on the timeline;
 *  otherwise they wait in the Media panel. */
async function importMedia() {
  const picked = await pickPaths({ accept: 'video/*,audio/*,image/*', multiple: true });
  const paths = (picked || []).map((e) => e.path).filter(Boolean);
  if (!paths.length) return;
  const place = !(project?.clips?.length);
  const r = await send({ import: paths, place });
  if (r && !place) {
    mediaSel = r.created?.[r.created.length - 1] || mediaSel;
    sideTab = 'media';
    renderSide();
  }
}

/* ── media panel ────────────────────────────────────────────── */

function placeAtPlayhead(mode, id = mediaSel) {
  const m = media(id);
  if (!m) { toast(t('plugin.capture.media.pickFirst', null, 'Select something in the Media panel first.'), { type: 'info' }); return; }
  const want = track(visual(m) ? targetV : targetA);
  const op = { op: 'insert_media', media: m.id, at: clock.t, mode };
  if (mediaFits(m, want)) op.track = want.id;
  ops([op]);
}

/** A drop from the Media panel or the Files window. Plain drop overwrites
 *  what is under it, Ctrl+drop inserts and pushes the rest (as in Premiere). */
async function dropOnTimeline({ track: trackId, t: at, event }) {
  const mode = event.ctrlKey || event.metaKey ? 'insert' : 'overwrite';
  const dt = event.dataTransfer;
  let id = dt.getData(MEDIA_MIME);
  if (!id) {
    let f = null;
    try { f = JSON.parse(dt.getData(SHINY_FILE_MIME) || 'null'); } catch (_) { /* noop */ }
    if (!f?.path) return;
    const r = await send({ import: [f.path], place: false });
    id = r?.created?.[0];
    if (!id) return;
  }
  const m = media(id);
  if (trackId && !mediaFits(m, track(trackId))) {
    toast(t('plugin.capture.media.wrongTrack', null, 'That track does not take this kind of media.'), { type: 'info' });
    return;
  }
  mediaSel = id;
  ops([{ op: 'insert_media', media: id, at, mode, track: trackId || 'new' }]);
}

function mediaUses(id) {
  return (project?.clips || []).filter((c) => c.media === id).length;
}

function renderMedia(body) {
  const bar = h('div', 'capture-media-bar');
  bar.append(
    toolButton('ui/plus', t('plugin.capture.editor.import', null, 'Add media'), importMedia),
    h('span', 'capture-bar-spacer'),
    toolButton('ui/insert', t('plugin.capture.media.insert', null, 'Insert at the playhead (,)'), () => placeAtPlayhead('insert')),
    toolButton('ui/overwrite', t('plugin.capture.media.overwrite', null, 'Overwrite at the playhead (.)'), () => placeAtPlayhead('overwrite')),
  );
  body.appendChild(bar);
  const list = project.media || [];
  if (!list.length) {
    body.appendChild(emptyState({ icon: 'ui/video', title: t('plugin.capture.media.empty', null, 'No media yet'), body: t('plugin.capture.media.emptyHint', null, 'Add videos, sounds and pictures, or drag them here from Files.') }));
  }
  const grid = h('div', 'capture-media-grid');
  for (const m of list) {
    const card = h('div', `capture-media-item${m.id === mediaSel ? ' is-selected' : ''}`);
    card.draggable = true;
    card.tabIndex = 0;
    card.dataset.media = m.id;
    const thumb = h('div', 'capture-media-thumb');
    if (visual(m)) thumb.style.backgroundImage = `url("/api/capture/media/thumbs?path=${encodeURIComponent(m.path)}&n=1")`;
    else thumb.appendChild(icon('ui/volume', { size: 22 }));
    if (m.kind !== 'image') thumb.appendChild(h('span', 'capture-media-dur', formatTimecode(m.duration || 0, 0)));
    const uses = mediaUses(m.id);
    if (uses) { const u = h('span', 'capture-media-uses', String(uses)); u.title = t('plugin.capture.media.uses', { n: uses }, `On the timeline ${uses}×`); thumb.appendChild(u); }
    const name = h('span', 'capture-media-name', m.label || m.path.split('/').pop());
    name.title = m.path;
    card.append(thumb, name);
    card.addEventListener('click', () => { mediaSel = m.id; renderSide(); });
    card.addEventListener('dblclick', () => placeAtPlayhead('overwrite', m.id));
    card.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') { e.preventDefault(); placeAtPlayhead('overwrite', m.id); }
    });
    card.addEventListener('dragstart', (e) => {
      dragMedia = m.id;
      e.dataTransfer.setData(MEDIA_MIME, m.id);
      e.dataTransfer.setData('text/plain', m.label || m.id);
      e.dataTransfer.effectAllowed = 'copy';
    });
    card.addEventListener('dragend', () => { dragMedia = null; });
    card.addEventListener('contextmenu', (e) => {
      e.preventDefault();
      mediaSel = m.id;
      popMenu(e, [
        [t('plugin.capture.media.insert', null, 'Insert at the playhead (,)'), () => placeAtPlayhead('insert', m.id)],
        [t('plugin.capture.media.overwrite', null, 'Overwrite at the playhead (.)'), () => placeAtPlayhead('overwrite', m.id)],
        [t('plugin.capture.media.newTracks', null, 'At the playhead on new tracks'), () => ops([{ op: 'place_media', media: m.id, at: clock.t, track: 'new' }])],
        [t('plugin.capture.media.remove', null, 'Remove from the project'), () => ops([{ op: 'remove_media', media: m.id }])],
      ]);
    });
    grid.appendChild(card);
  }
  body.appendChild(grid);
  // Files dragged in from the Files window join the panel.
  body.addEventListener('dragover', (e) => {
    if ([...(e.dataTransfer?.types || [])].includes(SHINY_FILE_MIME)) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; }
  });
  body.addEventListener('drop', async (e) => {
    let f = null;
    try { f = JSON.parse(e.dataTransfer.getData(SHINY_FILE_MIME) || 'null'); } catch (_) { /* noop */ }
    if (!f?.path) return;
    e.preventDefault();
    const r = await send({ import: [f.path], place: false });
    if (r?.created?.[0]) { mediaSel = r.created[0]; renderSide(); }
  });
}

function addCaption() {
  send({ ops: [{ op: 'add_caption', at: clock.t, dur: 2.5, text: t('plugin.capture.editor.newCaption', null, 'New caption') }] });
}

function exportMenu(anchor) {
  const surface = menuSurface({ className: 'capture-menu', onEscape: () => surface.remove() });
  if (inPt != null || outPt != null) {
    surface.appendChild(menuItem({ label: t('plugin.capture.export.range', { from: formatTimecode(inPt ?? 0, 1), to: formatTimecode(outPt ?? duration(), 1) }, `Only In – Out: ${formatTimecode(inPt ?? 0, 1)} – ${formatTimecode(outPt ?? duration(), 1)}`), disabled: true, onClick: () => {} }));
  }
  const presets = [['source', t('plugin.capture.export.source', null, 'Same as the project')], ['1080p', '1080p'], ['720p', '720p'], ['vertical', t('plugin.capture.export.vertical', null, 'Vertical 9:16 (Shorts, Reels)')], ['square', t('plugin.capture.export.square', null, 'Square 1:1')], ['gif', 'GIF']];
  for (const [id, label] of presets) {
    surface.appendChild(menuItem({ label, onClick: () => { surface.remove(); runExport(id); } }));
  }
  surface.classList.remove('hidden');
  document.body.appendChild(surface);
  const r = anchor.getBoundingClientRect();
  surface.style.left = `${r.left}px`;
  surface.style.top = `${r.bottom + 4}px`;
  surface.focusFirst?.();
  setTimeout(() => document.addEventListener('pointerdown', function off(ev) {
    if (!surface.contains(ev.target)) { surface.remove(); document.removeEventListener('pointerdown', off, true); }
  }, true));
}

async function runExport(preset) {
  try {
    const r = await apiFetch(`/api/capture/projects/${encodeURIComponent(project.id)}/export`, { method: 'POST', body: JSON.stringify({ preset, ...(inPt != null ? { from: inPt } : {}), ...(outPt != null ? { to: outPt } : {}) }) });
    const job = r?.data?.job;
    if (!job) return;
    const note = toast(t('plugin.capture.export.started', null, 'Exporting…'), { duration: 3000 });
    void note;
    const poll = async () => {
      const j = (await apiFetch(`/api/capture/jobs/${job}`).catch(() => null))?.data;
      if (!j) return;
      if (exportBtn) exportBtn.dataset.progress = j.state === 'done' ? '' : `${Math.round(j.progress * 100)}%`;
      if (j.state === 'done') {
        // A click shows the exported file in Files (Exports is not in the library).
        notify({
          app: 'Capture', title: t('plugin.capture.export.done', null, 'Video exported'), body: j.output_name, icon: 'ui/video', urgency: 'low',
          ...(j.output_path ? { plugin: 'files', open: { reveal: j.output_path } } : { plugin: 'capture' }),
        });
        if (j.warnings?.length) toast(j.warnings.join(' · '), { type: 'warning', duration: 9000 });
        return;
      }
      if (j.state === 'failed') {
        toast(t('plugin.capture.export.failed', { error: j.error || '' }, `Export failed: ${j.error || ''}`), { type: 'error', duration: 9000 });
        return;
      }
      setTimeout(poll, 700);
    };
    poll();
  } catch (e) {
    toast(e.message || String(e), { type: 'error' });
  }
}

let exportBtn = null;

function buildBar() {
  titleInput = input({ value: '' });
  titleInput.classList.add('capture-ed-title');
  titleInput.setAttribute('aria-label', t('plugin.capture.editor.title', null, 'Project title'));
  titleInput.addEventListener('change', () => ops([{ op: 'set_project', title: titleInput.value.trim() || project.title }]));
  exportBtn = button({ icon: 'ui/download', label: t('plugin.capture.export.label', null, 'Export'), size: 'sm', onClick: (e) => exportMenu(e.currentTarget) });
  const tools = h('div', 'capture-ed-tools');
  tools.setAttribute('role', 'group');
  tools.setAttribute('aria-label', t('plugin.capture.tool.label', null, 'Tools'));
  for (const [id, ic, , label] of TOOLS) {
    const b = toolButton(ic, label(), () => setTool(id));
    toolBtns.set(id, b);
    tools.appendChild(b);
  }
  snapBtn = toolButton('ui/magnet', t('plugin.capture.tool.snap', null, 'Snapping'), () => {
    snapOn = !snapOn;
    snapBtn.setAttribute('aria-pressed', String(snapOn));
    snapBtn.classList.toggle('is-on', snapOn);
  });
  snapBtn.setAttribute('aria-pressed', 'true');
  snapBtn.classList.add('is-on');
  tools.appendChild(snapBtn);
  const bar = toolbar([
    titleInput,
    toolButton('ui/undo', t('plugin.capture.editor.undo', null, 'Undo'), undo),
    toolButton('ui/plus', t('plugin.capture.editor.import', null, 'Add media'), importMedia),
    toolButton('ui/type', t('plugin.capture.editor.addCaption', null, 'Add a caption'), addCaption),
    tools,
    toolButton('ui/magic-wand', t('plugin.capture.editor.ai', null, 'AI'), () => { sideTab = 'ai'; renderSide(); }),
    h('span', 'capture-bar-spacer'),
    exportBtn,
  ], { className: 'capture-ed-bar', label: t('plugin.capture.editor.label', null, 'Editor') });
  setTool(tool);
  return bar;
}

/* ── render ─────────────────────────────────────────────────── */

let emptyEl = null;

function render() {
  if (!root) return;
  const has = !!project;
  emptyEl.hidden = has;
  root.querySelector('.capture-ed-work').hidden = !has;
  if (!has) return;
  if (document.activeElement !== titleInput) titleInput.value = project.title;
  tl.setTracks(project.tracks.map((x) => ({ id: x.id, label: x.name || x.id, kind: x.kind, muted: x.muted || (x.kind === 'audio' && project.tracks.some((y) => y.solo) && !x.solo), hidden: x.hidden, locked: x.locked, solo: x.solo, height: x.kind === 'audio' ? 48 : OVERLAY_TRACK_KINDS.has(x.kind) ? 34 : 56 })));
  tl.setItems(itemsFromProject());
  tl.setDuration(duration());
  fitStage();
  if (lastRev !== `${project.id}:${project.revision}`) {
    lastRev = `${project.id}:${project.revision}`;
    player?.changed();
  }
  renderSide();
}

function mount() {
  root = h('div', 'capture-editor');
  emptyEl = emptyState({ icon: 'ui/scissors', title: t('plugin.capture.editor.empty', null, 'Open a project'), body: t('plugin.capture.editor.emptyHint', null, 'Pick a recording in the Library, or start a project and add any video, sound or picture.') });
  const work = h('div', 'capture-ed-work');
  const main = h('div', 'capture-ed-main');
  main.append(buildStage(), buildSide());
  work.append(buildBar(), main, buildTimeline());
  root.append(emptyEl, work);
  work.hidden = true;
  player = previewPlayer({ stage: stageEl, getProject: () => project, onTime, onBand: (list) => tl?.setBand(list), onState });
  window.addEventListener('keydown', trackAlt, true);
  window.addEventListener('keyup', trackAlt, true);
  return root;
}

async function open(id) {
  player?.pause();
  stopShuttle();
  clock = { t: 0 };
  selectedId = null;
  inPt = null;
  outPt = null;
  lastRev = null;
  try {
    await load(id);
    tl.zoomToFit();
    renderRange();
    seek(0);
    startPolling();
  } catch (e) {
    toast(e.message || String(e), { type: 'error' });
  }
}

function show() {
  render();
}

function unmount() {
  stopShuttle();
  stopPolling();
  player?.destroy();
  player = null;
  window.removeEventListener('keydown', trackAlt, true);
  window.removeEventListener('keyup', trackAlt, true);
  toolBtns.clear();
  tl?.destroy();
  tl = null;
  root?.remove();
  root = null;
  project = null;
}

export default { mount, open, show, unmount };
