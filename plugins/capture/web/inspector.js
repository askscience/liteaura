import {
  element as h, button, toolButton, segmented, slider, toggleRow, field, select, disclosure,
} from '../../ui/index.js';
import { t } from '../../js/i18n.js';
import { pickPaths } from '../../js/filePicker.js';

/**
 * capture/inspector.js — the clip inspector: clip, motion (with
 * keyframes), colour, effects, audio and transitions. Every change is an
 * operation for the server; the preview shows its render.
 */

const open = new Set(['clip', 'motion', 'audio']);

const KEY_BASE = {
  x: (c) => c.rect?.x ?? 0,
  y: (c) => c.rect?.y ?? 0,
  scale: () => 1,
  rotate: (c) => c.fx?.rotate ?? 0,
  opacity: (c) => c.opacity ?? 1,
  volume: (c) => c.volume ?? 1,
};

/** Linear between keys, held outside (as the server). */
export function valueAt(c, prop, u) {
  const keys = (c.keys || []).filter((k) => k.prop === prop).sort((a, b) => a.t - b.t);
  if (!keys.length) return KEY_BASE[prop]?.(c) ?? 0;
  if (u <= keys[0].t) return keys[0].v;
  for (let i = 1; i < keys.length; i++) {
    if (u <= keys[i].t) {
      const a = keys[i - 1];
      const b = keys[i];
      return a.v + (b.v - a.v) * ((u - a.t) / Math.max(1e-9, b.t - a.t));
    }
  }
  return keys[keys.length - 1].v;
}

const clipLen = (c) => (c.hold > 0 ? c.hold : Math.max(0, (c.out - c.in) / (c.speed || 1)));

function section(id, title, children, actions) {
  return disclosure({
    title, open: open.has(id), children, actions,
    onToggle: (o) => { if (o) open.add(id); else open.delete(id); },
  });
}

/**
 * A slider row. `key` makes it keyframable: a diamond toggles a key at
 * the playhead, and while the property has keys a change sets a key.
 */
function num(label, value, { min = 0, max = 1, step = 0.01, fmt = (v) => v, onChange, key }) {
  const s = slider({ min, max, step, value, onInput: (v) => { out.textContent = fmt(v); } });
  s.addEventListener('change', () => onChange(Number(s.value)));
  s.setAttribute('aria-label', label);
  const out = h('span', 'capture-num-out', fmt(value));
  const row = h('div', 'capture-num');
  row.append(s, out);
  if (key) {
    const d = toolButton('ui/diamond', key.on
      ? t('plugin.capture.insp.keyRemove', null, 'Remove the key at the playhead')
      : t('plugin.capture.insp.keyAdd', null, 'Add a key at the playhead'), key.toggle);
    d.classList.toggle('is-key', !!key.here);
    d.classList.toggle('is-keyed', !!key.on);
    row.append(d);
  }
  return field({ label, control: row });
}

function pct(v) { return `${Math.round(v * 100)}%`; }

/**
 * @param {HTMLElement} body
 * @param {{ project: any, clip: any, t: number, ops: (list: any[]) => any,
 *   split: (id: string) => void, remove: (id: string) => void }} ctx
 */
export function renderClipInspector(body, ctx) {
  const { project, clip: c, ops } = ctx;
  const tr = project.tracks.find((x) => x.id === c.track);
  const m = project.media.find((x) => x.id === c.media);
  const video = tr?.kind === 'video';
  const audioClip = tr?.kind === 'audio';
  const fx = c.fx || {};
  const u = Math.max(0, Math.min(clipLen(c), ctx.t - c.at));
  const setFx = (patch) => ops([{ op: 'set_fx', clip: c.id, ...patch }]);
  const set = (patch) => ops([{ op: 'set_clip', clip: c.id, ...patch }]);

  // Keyframes for one property at the playhead.
  const keyed = (prop, baseSet) => {
    const keys = (c.keys || []).filter((k) => k.prop === prop);
    const here = keys.find((k) => Math.abs(k.t - u) < 0.5 / (project.fps || 30));
    return {
      on: keys.length > 0,
      here: !!here,
      value: valueAt(c, prop, u),
      toggle: () => (here
        ? ops([{ op: 'delete_key', clip: c.id, prop, t: here.t }])
        : ops([{ op: 'add_key', clip: c.id, prop, t: u, v: valueAt(c, prop, u) }])),
      change: (v) => (keys.length ? ops([{ op: 'add_key', clip: c.id, prop, t: u, v }]) : baseSet(v)),
    };
  };

  body.append(h('h3', 'capture-ed-h', m?.label || ''));
  if (c.hold > 0) body.append(h('p', 'capture-hint', t('plugin.capture.insp.freeze', null, 'Freeze frame')));

  /* Clip */
  const clipRows = [];
  if (c.hold <= 0 && m?.kind !== 'image') {
    const speeds = [0.25, 0.5, 1, 1.5, 2, 4, 8];
    clipRows.push(field({
      label: t('plugin.capture.editor.speed', null, 'Speed'),
      control: segmented({
        label: t('plugin.capture.editor.speed', null, 'Speed'),
        value: String(speeds.includes(c.speed) ? c.speed : 1),
        options: speeds.map((v) => ({ value: String(v), label: `${v}×` })),
        onChange: (v) => set({ speed: Number(v) }),
      }),
    }));
    clipRows.push(toggleRow({ label: t('plugin.capture.insp.reverse', null, 'Play backwards'), checked: !!c.reverse, onChange: (v) => set({ reverse: v }) }));
  }
  clipRows.push(num(t('plugin.capture.editor.fadeIn', null, 'Fade in'), c.fade_in, { max: 5, step: 0.1, fmt: (v) => `${Number(v).toFixed(1)} s`, onChange: (v) => set({ fade_in: v }) }));
  clipRows.push(num(t('plugin.capture.editor.fadeOut', null, 'Fade out'), c.fade_out, { max: 5, step: 0.1, fmt: (v) => `${Number(v).toFixed(1)} s`, onChange: (v) => set({ fade_out: v }) }));
  body.append(section('clip', t('plugin.capture.insp.clip', null, 'Clip'), clipRows));

  /* Motion */
  if (video) {
    const r = c.rect || { x: 0, y: 0, w: 1, h: 1 };
    const presets = {
      full: { x: 0, y: 0, w: 1, h: 1 },
      br: { x: 0.74, y: 0.66, w: 0.22, h: 0.22 * (project.width / project.height) },
      bl: { x: 0.04, y: 0.66, w: 0.22, h: 0.22 * (project.width / project.height) },
      left: { x: 0, y: 0, w: 0.5, h: 1 },
    };
    const rows = [];
    rows.push(field({
      label: t('plugin.capture.editor.place', null, 'Placement'),
      control: segmented({
        label: t('plugin.capture.editor.place', null, 'Placement'),
        value: Object.entries(presets).find(([, p]) => Math.abs(p.x - r.x) < 0.01 && Math.abs(p.w - r.w) < 0.01)?.[0] || '',
        options: [
          { value: 'full', label: t('plugin.capture.editor.full', null, 'Full') },
          { value: 'br', label: t('plugin.capture.editor.cornerR', null, 'Corner ↘') },
          { value: 'bl', label: t('plugin.capture.editor.cornerL', null, 'Corner ↙') },
          { value: 'left', label: t('plugin.capture.editor.half', null, 'Half') },
        ],
        onChange: (v) => set({ rect: presets[v], ...(v === 'br' || v === 'bl' ? { radius: 1 } : {}) }),
      }),
    }));
    const kx = keyed('x', (v) => set({ rect: { ...r, x: v } }));
    const ky = keyed('y', (v) => set({ rect: { ...r, y: v } }));
    const ks = keyed('scale', (v) => (Math.abs(v - 1) < 1e-6 ? null : ops([{ op: 'add_key', clip: c.id, prop: 'scale', t: u, v }])));
    const kr = keyed('rotate', (v) => setFx({ rotate: v }));
    const ko = keyed('opacity', (v) => set({ opacity: v }));
    rows.push(num(t('plugin.capture.insp.x', null, 'Position X'), kx.value, { min: -1, max: 1, step: 0.005, fmt: pct, onChange: kx.change, key: kx }));
    rows.push(num(t('plugin.capture.insp.y', null, 'Position Y'), ky.value, { min: -1, max: 1, step: 0.005, fmt: pct, onChange: ky.change, key: ky }));
    rows.push(num(t('plugin.capture.insp.scale', null, 'Scale'), ks.value, { min: 0.1, max: 4, step: 0.01, fmt: pct, onChange: ks.change, key: ks }));
    rows.push(num(t('plugin.capture.insp.rotate', null, 'Rotation'), kr.value, { min: -180, max: 180, step: 1, fmt: (v) => `${Math.round(v)}°`, onChange: kr.change, key: kr }));
    rows.push(num(t('plugin.capture.editor.opacity', null, 'Opacity'), ko.value, { fmt: pct, onChange: ko.change, key: ko }));
    rows.push(num(t('plugin.capture.editor.radius', null, 'Corner roundness'), c.radius, { fmt: pct, onChange: (v) => set({ radius: v }) }));
    const crop = h('div', 'capture-crop');
    for (const [k, label] of [['crop_l', t('plugin.capture.insp.cropL', null, 'Crop left')], ['crop_r', t('plugin.capture.insp.cropR', null, 'Crop right')], ['crop_t', t('plugin.capture.insp.cropT', null, 'Crop top')], ['crop_b', t('plugin.capture.insp.cropB', null, 'Crop bottom')]]) {
      crop.append(num(label, fx[k] || 0, { max: 0.45, step: 0.005, fmt: pct, onChange: (v) => setFx({ [k]: v }) }));
    }
    rows.push(crop);
    const flips = h('div', 'capture-ed-actions');
    const fh = toolButton('ui/flip-h', t('plugin.capture.insp.flipH', null, 'Flip horizontally'), () => setFx({ flip_h: !fx.flip_h }));
    const fv = toolButton('ui/flip-v', t('plugin.capture.insp.flipV', null, 'Flip vertically'), () => setFx({ flip_v: !fx.flip_v }));
    fh.setAttribute('aria-pressed', String(!!fx.flip_h));
    fv.setAttribute('aria-pressed', String(!!fx.flip_v));
    flips.append(fh, fv);
    rows.push(flips);
    body.append(section('motion', t('plugin.capture.insp.motion', null, 'Motion'), rows));

    /* Colour */
    const reset = toolButton('ui/refresh', t('plugin.capture.insp.reset', null, 'Reset'), () => setFx({ brightness: 0, contrast: 1, saturation: 1, gamma: 1, temperature: 6500, lut: '' }));
    const lutName = fx.lut ? fx.lut.split('/').pop() : t('plugin.capture.insp.noLut', null, 'None');
    const lut = button({
      icon: 'ui/palette', label: lutName, size: 'sm', variant: 'ghost',
      onClick: async () => {
        const picked = await pickPaths({ accept: '.cube', multiple: false });
        const path = picked?.[0]?.path;
        if (path) setFx({ lut: path });
      },
    });
    const lutRow = h('div', 'capture-ed-actions');
    lutRow.append(lut);
    if (fx.lut) lutRow.append(toolButton('ui/close', t('plugin.capture.insp.lutOff', null, 'Remove the LUT'), () => setFx({ lut: '' })));
    body.append(section('color', t('plugin.capture.insp.color', null, 'Colour'), [
      num(t('plugin.capture.insp.brightness', null, 'Exposure'), fx.brightness ?? 0, { min: -1, max: 1, step: 0.01, fmt: (v) => Number(v).toFixed(2), onChange: (v) => setFx({ brightness: v }) }),
      num(t('plugin.capture.insp.contrast', null, 'Contrast'), fx.contrast ?? 1, { min: 0, max: 3, step: 0.01, fmt: pct, onChange: (v) => setFx({ contrast: v }) }),
      num(t('plugin.capture.insp.saturation', null, 'Saturation'), fx.saturation ?? 1, { min: 0, max: 3, step: 0.01, fmt: pct, onChange: (v) => setFx({ saturation: v }) }),
      num(t('plugin.capture.insp.gamma', null, 'Gamma'), fx.gamma ?? 1, { min: 0.1, max: 4, step: 0.01, fmt: (v) => Number(v).toFixed(2), onChange: (v) => setFx({ gamma: v }) }),
      num(t('plugin.capture.insp.temperature', null, 'Temperature'), fx.temperature ?? 6500, { min: 2000, max: 12000, step: 50, fmt: (v) => `${Math.round(v)} K`, onChange: (v) => setFx({ temperature: v }) }),
      field({ label: 'LUT', control: lutRow }),
    ], [reset]));

    /* Effects */
    const chromaOn = !!fx.chroma;
    const color = document.createElement('input');
    color.type = 'color';
    color.className = 'capture-color';
    color.value = /^#[0-9a-f]{6}$/i.test(fx.chroma || '') ? fx.chroma : '#00ff00';
    color.setAttribute('aria-label', t('plugin.capture.insp.keyColor', null, 'Key colour'));
    color.addEventListener('change', () => setFx({ chroma: color.value }));
    const fxRows = [
      num(t('plugin.capture.insp.blur', null, 'Blur'), fx.blur ?? 0, { max: 10, step: 0.1, fmt: (v) => Number(v).toFixed(1), onChange: (v) => setFx({ blur: v }) }),
      num(t('plugin.capture.insp.sharpen', null, 'Sharpen'), fx.sharpen ?? 0, { max: 3, step: 0.05, fmt: (v) => Number(v).toFixed(2), onChange: (v) => setFx({ sharpen: v }) }),
      num(t('plugin.capture.insp.vignette', null, 'Vignette'), fx.vignette ?? 0, { fmt: pct, onChange: (v) => setFx({ vignette: v }) }),
      toggleRow({ label: t('plugin.capture.insp.chroma', null, 'Green screen'), checked: chromaOn, onChange: (v) => setFx({ chroma: v ? color.value : '' }) }),
    ];
    if (chromaOn) {
      fxRows.push(field({ label: t('plugin.capture.insp.keyColor', null, 'Key colour'), control: color }));
      fxRows.push(num(t('plugin.capture.insp.similarity', null, 'Similarity'), fx.chroma_similarity ?? 0.15, { min: 0.01, max: 1, fmt: pct, onChange: (v) => setFx({ chroma_similarity: v }) }));
      fxRows.push(num(t('plugin.capture.insp.softness', null, 'Edge softness'), fx.chroma_blend ?? 0.05, { fmt: pct, onChange: (v) => setFx({ chroma_blend: v }) }));
    }
    fxRows.push(toggleRow({
      label: t('plugin.capture.insp.stabilize', null, 'Stabilize'),
      hint: t('plugin.capture.insp.stabilizeHint', null, 'Analysed once in the background'),
      checked: !!fx.stabilize, onChange: (v) => setFx({ stabilize: v }),
    }));
    body.append(section('effects', t('plugin.capture.insp.effects', null, 'Effects'), fxRows));
  }

  /* Audio */
  const hasSound = audioClip || (m && m.audio_tracks > 0 && video && !project.clips.some((x) => x.link && x.link === c.link && x.id !== c.id));
  if (hasSound || audioClip) {
    const kv = keyed('volume', (v) => set({ volume: v }));
    const rows = [
      num(t('plugin.capture.editor.volume', null, 'Volume'), kv.value, { max: 2, fmt: pct, onChange: kv.change, key: kv }),
      num(t('plugin.capture.insp.gain', null, 'Gain'), fx.gain_db ?? 0, { min: -30, max: 30, step: 0.5, fmt: (v) => `${v > 0 ? '+' : ''}${Number(v).toFixed(1)} dB`, onChange: (v) => setFx({ gain_db: v }) }),
      num(t('plugin.capture.insp.denoise', null, 'Noise reduction'), fx.denoise ?? 0, { step: 0.1, fmt: pct, onChange: (v) => setFx({ denoise: v }) }),
    ];
    if ((m?.tracks?.length || 0) > 1) {
      rows.push(field({
        label: t('plugin.capture.editor.source', null, 'Sound source'),
        control: select({
          options: m.tracks.map((name, i) => ({ value: String(i), label: t(`plugin.capture.editor.track.${name}`, null, name) })),
          value: String(c.audio_track),
          onChange: (v) => set({ audio_track: Number(v) }),
        }),
      }));
    }
    const acts = h('div', 'capture-ed-actions');
    acts.append(button({ icon: 'ui/volume', label: t('plugin.capture.insp.normalize', null, 'Normalize loudness'), size: 'sm', variant: 'ghost', onClick: () => ops([{ op: 'normalize', clips: [c.id] }]) }));
    rows.push(acts);
    body.append(section('audio', t('plugin.capture.insp.audio', null, 'Audio'), rows));
  }

  /* Transitions */
  const xs = (project.transitions || []).filter((x) => x.a === c.id || x.b === c.id);
  const kinds = audioClip ? [] : (ctx.kinds || []);
  const trRows = [];
  for (const x of xs) {
    const row = h('div', 'capture-trans');
    const side = x.a === c.id ? t('plugin.capture.insp.atEnd', null, 'At the end') : t('plugin.capture.insp.atStart', null, 'At the start');
    row.append(h('span', 'capture-trans-side', side));
    if (x.kind !== 'crossfade' && kinds.length) {
      row.append(select({
        options: kinds.map((k) => ({ value: k, label: t(`plugin.capture.trans.${k}`, null, k.replace(/_/g, ' ')) })),
        value: x.kind,
        onChange: (v) => ops([{ op: 'set_transition', id: x.id, kind: v }]),
      }));
    } else {
      row.append(h('span', '', t('plugin.capture.trans.crossfade', null, 'Crossfade')));
    }
    row.append(toolButton('ui/trash', t('plugin.capture.editor.delete', null, 'Delete'), () => ops([{ op: 'delete_transition', id: x.id }])));
    trRows.push(row);
    trRows.push(num(t('plugin.capture.insp.duration', null, 'Duration'), x.dur, { min: 0.1, max: 4, step: 0.05, fmt: (v) => `${Number(v).toFixed(2)} s`, onChange: (v) => ops([{ op: 'set_transition', id: x.id, dur: v }]) }));
  }
  const addRow = h('div', 'capture-ed-actions');
  if (!xs.some((x) => x.b === c.id)) addRow.append(button({ icon: 'ui/plus', label: t('plugin.capture.insp.addStart', null, 'At the start'), size: 'sm', variant: 'ghost', onClick: () => ops([{ op: 'add_transition', clip: c.id, edge: 'in', kind: 'dissolve', dur: 1 }]) }));
  if (!xs.some((x) => x.a === c.id)) addRow.append(button({ icon: 'ui/plus', label: t('plugin.capture.insp.addEnd', null, 'At the end'), size: 'sm', variant: 'ghost', onClick: () => ops([{ op: 'add_transition', clip: c.id, edge: 'out', kind: 'dissolve', dur: 1 }]) }));
  trRows.push(addRow);
  body.append(section('trans', t('plugin.capture.insp.transitions', null, 'Transitions'), trRows));

  /* Actions */
  const linked = c.link && project.clips.some((x) => x.link === c.link && x.id !== c.id);
  const actions = h('div', 'capture-ed-actions');
  actions.append(...[
    toolButton('ui/scissors', t('plugin.capture.editor.split', null, 'Split at the playhead'), () => ctx.split(c.id)),
    linked
      ? toolButton('ui/unlink', t('plugin.capture.insp.unlink', null, 'Unlink picture and sound'), () => ops([{ op: 'unlink', clip: c.id }]))
      : null,
    c.hold <= 0 && video ? toolButton('ui/snowflake', t('plugin.capture.insp.freezeAdd', null, 'Freeze frame at the playhead'), () => ops([{ op: 'freeze_frame', clip: c.id, t: ctx.t, dur: 2 }])) : null,
    toolButton('ui/copy', t('plugin.capture.insp.duplicate', null, 'Duplicate'), () => ops([{ op: 'duplicate', clips: [c.id] }])),
    toolButton('ui/trash', t('plugin.capture.editor.delete', null, 'Delete'), () => ctx.remove(c.id), { danger: true }),
  ].filter(Boolean));
  body.append(actions);
}
