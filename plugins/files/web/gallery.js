/**
 * gallery.js — the layout of the Files gallery, kept free of the DOM so it
 * can be tested on its own (gallery.test.mjs).
 *
 * The gallery shows a folder as: its subfolders in a row of big glyphs, then
 * the files grouped by the day (or the month) they were last changed, newest
 * first. A group made mostly of pictures is a justified gallery: every row
 * fills the width and every picture keeps its shape. A group made mostly of
 * documents names every item under its preview or its glyph instead.
 */

/** What a file is in the gallery: its picture, its page, or its glyph. */
export function itemKind(entry) {
  if (entry.is_image || entry.is_video) return 'media';
  if (entry.is_pdf || entry.is_office || entry.is_text) return 'page';
  return 'glyph';
}

const SLIDES = new Set(['odp', 'ppt', 'pptx', 'key']);

/**
 * Width over height of the box a file is drawn in. Pictures keep their own
 * shape when the listing knows it (`w`/`h`, from the file's header); a page is
 * A4 upright, a slide 16:9, a glyph square.
 */
export function aspectOf(entry) {
  const kind = itemKind(entry);
  if (kind === 'media') {
    if (entry.w > 0 && entry.h > 0) return clamp(entry.w / entry.h, 0.4, 3.2);
    return entry.is_video ? 16 / 9 : 4 / 3;
  }
  if (kind === 'page') return SLIDES.has(String(entry.ext || '').toLowerCase()) ? 16 / 9 : 210 / 297;
  return 1;
}

function clamp(v, lo, hi) {
  return Math.min(hi, Math.max(lo, v));
}

/** The type filter of the bar: everything, photos, videos or documents. */
export function matchesType(entry, filter) {
  if (filter === 'photo') return !!entry.is_image;
  if (filter === 'video') return !!entry.is_video;
  if (filter === 'doc') return entry.kind !== 'dir' && !entry.is_image && !entry.is_video;
  return true;
}

/** Folders by name, then files newest first (the gallery's own order). */
export function galleryOrder(list) {
  const dirs = list.filter((e) => e.kind === 'dir')
    .sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' }));
  const files = list.filter((e) => e.kind !== 'dir')
    .sort((a, b) => (b.modified || 0) - (a.modified || 0)
      || a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' }));
  return [...dirs, ...files];
}

const DAY = 86_400_000;

function startOfDay(ms) {
  const d = new Date(ms);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

/**
 * Group files (already newest first) by when they changed.
 *
 * A folder of pictures whose files span a few days (a trip, an event) is
 * grouped by day. A folder that spans longer, or one that is mostly
 * documents (where what counts is how recent a file is, not its day), is
 * grouped like a mailbox: today, yesterday, this week, then one group per
 * month. `now` is a timestamp in ms; the result
 * carries a `when` descriptor the caller turns into a label:
 *   { type: 'today' } | { type: 'yesterday' } | { type: 'week' }
 *   | { type: 'day', ms } | { type: 'month', ms } | { type: 'undated' }
 */
export function groupByDate(files, now = Date.now()) {
  const today = startOfDay(now);
  const dated = files.filter((f) => f.modified > 0);
  const days = new Set(dated.map((f) => startOfDay(f.modified * 1000)));
  const span = dated.length ? (dated[0].modified - dated[dated.length - 1].modified) * 1000 : 0;
  const media = files.filter((f) => itemKind(f) === 'media').length;
  const byDay = media * 2 >= files.length && (days.size <= 12 || span <= 45 * DAY);
  const groups = [];
  let current = null;
  for (const file of files) {
    const when = file.modified > 0 ? describe(file.modified * 1000, today, byDay) : { type: 'undated' };
    const key = JSON.stringify(when);
    if (!current || current.key !== key) {
      current = { key, when, items: [] };
      groups.push(current);
    }
    current.items.push(file);
  }
  return groups;
}

function describe(ms, today, byDay) {
  const day = startOfDay(ms);
  if (day >= today) return { type: 'today' };
  if (day >= today - DAY) return { type: 'yesterday' };
  if (byDay) return { type: 'day', ms: day };
  if (day > today - 7 * DAY) return { type: 'week' };
  const d = new Date(ms);
  return { type: 'month', ms: new Date(d.getFullYear(), d.getMonth(), 1).getTime() };
}

/** Sizes of the gallery for a content area `width` px wide. */
export function metrics(width) {
  const narrow = width < 560;
  return narrow
    ? { media: 118, mediaGap: 3, caption: 104, captionGap: 10, captionWidth: 100 }
    : { media: 178, mediaGap: 6, caption: 150, captionGap: 18, captionWidth: 132 };
}

/**
 * Lay one group out in rows for a content area `width` px wide.
 *
 * Returns `{ captions, rows }`; every row is `{ height, items: [{ entry,
 * width, height }] }` with whole pixels. With `captions` false the pictures
 * (and any page riding along) fill each row edge to edge, and items that only
 * have a glyph follow in a captioned row of their own, so no file is ever
 * shown without a picture or a name.
 */
export function layoutGroup(items, width, m = metrics(width)) {
  const W = Math.max(1, Math.floor(width));
  const media = items.filter((e) => itemKind(e) === 'media').length;
  const captions = media * 2 < items.length;
  if (captions) return { captions, rows: captionRows(items, W, m) };
  const flow = items.filter((e) => itemKind(e) !== 'glyph');
  const glyphs = items.filter((e) => itemKind(e) === 'glyph');
  return { captions, rows: justifiedRows(flow, W, m), trailing: glyphs.length ? captionRows(glyphs, W, m) : [] };
}

function justifiedRows(items, W, m) {
  const rows = [];
  let row = [];
  let sum = 0;
  const gapOf = (n) => m.mediaGap * Math.max(0, n - 1);
  const flush = (full) => {
    if (!row.length) return;
    // A full row is scaled to the width; the last one keeps the target height
    // unless it nearly fills the width anyway.
    const fits = sum * m.media + gapOf(row.length) >= W * 0.8;
    const h = full || fits ? (W - gapOf(row.length)) / sum : m.media;
    rows.push(sizeRow(row, h, full || fits ? W - gapOf(row.length) : null));
    row = [];
    sum = 0;
  };
  for (const entry of items) {
    row.push(entry);
    sum += aspectOf(entry);
    if (sum * m.media + gapOf(row.length) >= W) flush(true);
  }
  flush(false);
  return rows;
}

/** Whole-pixel widths for a row of height `h`; a filled row's widths add up
 *  to `total` exactly (the rounding error goes to the last item). */
function sizeRow(row, h, total) {
  const height = Math.max(1, Math.round(h));
  const items = row.map((entry) => ({ entry, width: Math.max(1, Math.round(aspectOf(entry) * h)), height }));
  if (total != null) {
    const drift = Math.round(total) - items.reduce((n, it) => n + it.width, 0);
    items[items.length - 1].width = Math.max(1, items[items.length - 1].width + drift);
  }
  return { height, items };
}

function captionRows(items, W, m) {
  const rows = [];
  let row = [];
  let used = 0;
  for (const entry of items) {
    const kind = itemKind(entry);
    // The box is as tall as the row; a picture or a page keeps its shape in
    // it, and the slot is never narrower than the name under it needs.
    const box = kind === 'glyph' ? m.captionWidth : Math.round(aspectOf(entry) * m.caption);
    const slot = Math.max(box, m.captionWidth);
    if (row.length && used + m.captionGap + slot > W) {
      rows.push({ height: m.caption, items: row });
      row = [];
      used = 0;
    }
    used += (row.length ? m.captionGap : 0) + slot;
    row.push({ entry, width: Math.min(slot, W), height: m.caption });
  }
  if (row.length) rows.push({ height: m.caption, items: row });
  return rows;
}

/** "1:24", "12:05", "1:02:33" for a duration in seconds. */
export function formatDuration(secs) {
  const s = Math.max(0, Math.round(Number(secs) || 0));
  const h = Math.floor(s / 3600);
  const mm = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, '0');
  return h ? `${h}:${String(mm).padStart(2, '0')}:${ss}` : `${mm}:${ss}`;
}
