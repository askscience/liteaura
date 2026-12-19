// node plugins/files/web/gallery.test.mjs — the gallery's layout, no DOM.
import assert from 'node:assert/strict';
import { aspectOf, galleryOrder, groupByDate, itemKind, layoutGroup, matchesType, metrics, formatDuration } from './gallery.js';

const photo = (name, w, h, modified = 1) => ({ name, kind: 'file', is_image: true, w, h, modified });
const video = (name, modified = 1) => ({ name, kind: 'file', is_video: true, modified });
const pdf = (name, modified = 1) => ({ name, kind: 'file', is_pdf: true, ext: 'pdf', modified });
const zip = (name, modified = 1) => ({ name, kind: 'file', is_archive: true, ext: 'zip', modified });
const dir = (name) => ({ name, kind: 'dir', modified: 5 });

// Kinds and shapes.
assert.equal(itemKind(photo('a', 4, 3)), 'media');
assert.equal(itemKind(pdf('a')), 'page');
assert.equal(itemKind(zip('a')), 'glyph');
assert.equal(aspectOf(photo('a', 3000, 2000)), 1.5);
assert.equal(aspectOf(video('v')), 16 / 9);
assert.equal(aspectOf(photo('p', 100, 10000)), 0.4, 'a sliver is clamped');
assert.equal(aspectOf({ ...pdf('s'), ext: 'pptx', is_office: true }), 16 / 9);

// The type filter keeps folders out of the documents.
assert.ok(matchesType(photo('a', 1, 1), 'photo'));
assert.ok(!matchesType(video('v'), 'photo'));
assert.ok(matchesType(pdf('d'), 'doc'));
assert.ok(!matchesType(dir('x'), 'doc'));

// Folders first by name, then files newest first.
const order = galleryOrder([photo('old', 1, 1, 10), dir('b'), photo('new', 1, 1, 20), dir('a')]);
assert.deepEqual(order.map((e) => e.name), ['a', 'b', 'new', 'old']);

// A trip of a few days is grouped by day; a long span by today/week/month.
const now = new Date(2026, 11, 19, 12).getTime();
const at = (y, mo, d) => new Date(y, mo, d, 10).getTime() / 1000;
const trip = [photo('1', 1, 1, at(2026, 7, 9)), photo('2', 1, 1, at(2026, 7, 9)), photo('3', 1, 1, at(2026, 7, 8))];
const tg = groupByDate(trip, now);
assert.equal(tg.length, 2);
assert.deepEqual(tg.map((g) => g.when.type), ['day', 'day']);
assert.equal(tg[0].items.length, 2);
const many = [];
for (let i = 0; i < 40; i++) many.push(photo(`m${i}`, 1, 1, at(2026, 11, 19) - i * 86400 * 5));
const mg = groupByDate(many, now);
assert.equal(mg[0].when.type, 'today');
assert.ok(mg.some((g) => g.when.type === 'week'));
assert.ok(mg.some((g) => g.when.type === 'month'));
assert.deepEqual(groupByDate([{ name: 'x', kind: 'file', modified: 0 }], now)[0].when, { type: 'undated' });
// A folder of documents goes by how recent, even over a few days.
const doc = (name, t) => ({ name, kind: 'file', ext: 'pdf', modified: t });
const dg = groupByDate([doc('a', at(2026, 11, 17)), doc('b', at(2026, 11, 16)), doc('c', at(2026, 7, 14)), doc('d', at(2026, 7, 13))], now);
assert.deepEqual(dg.map((g) => g.when.type), ['week', 'month']);
assert.equal(dg[1].items.length, 2);

// A justified row fills the width exactly and keeps every picture's shape.
const W = 1000;
const m = metrics(W);
const pics = [photo('a', 3, 2), photo('b', 1, 1), photo('c', 2, 3), photo('d', 3, 2), photo('e', 4, 3), photo('f', 3, 2), photo('g', 1, 1)];
const lay = layoutGroup(pics, W, m);
assert.equal(lay.captions, false);
const first = lay.rows[0];
const used = first.items.reduce((n, it) => n + it.width, 0) + m.mediaGap * (first.items.length - 1);
assert.equal(used, W, 'a full row is exactly as wide as the content');
assert.ok(first.height <= m.media);
for (const it of first.items) assert.ok(Math.abs(it.width / it.height - aspectOf(it.entry)) < 0.05);
// The last row keeps the target height when it is short.
const last = lay.rows.at(-1);
assert.ok(last.items.reduce((n, it) => n + it.width, 0) < W);
assert.equal(last.height, m.media);

// A glyph-only file in a picture group gets a captioned row of its own.
const mixed = layoutGroup([photo('a', 3, 2), photo('b', 3, 2), pdf('t'), zip('z')], W, m);
assert.equal(mixed.captions, false);
assert.ok(mixed.rows.flatMap((r) => r.items).some((it) => it.entry.name === 't'), 'a page rides along');
assert.deepEqual(mixed.trailing.flatMap((r) => r.items).map((it) => it.entry.name), ['z']);

// Mostly documents: every slot wraps, none narrower than its caption.
const docs = layoutGroup([pdf('a'), pdf('b'), zip('c'), photo('d', 3, 2), pdf('e'), pdf('f'), pdf('g'), pdf('h')], 600, metrics(600));
assert.equal(docs.captions, true);
for (const row of docs.rows) {
  const width = row.items.reduce((n, it) => n + it.width, 0) + metrics(600).captionGap * (row.items.length - 1);
  assert.ok(width <= 600, `row of ${width}px fits`);
  for (const it of row.items) assert.ok(it.width >= metrics(600).captionWidth);
}
assert.ok(docs.rows.length >= 2, 'documents wrap');

// Narrow (phone) sizes.
assert.equal(metrics(390).media, 118);

assert.equal(formatDuration(84), '1:24');
assert.equal(formatDuration(3753), '1:02:33');
console.log('gallery ok');
