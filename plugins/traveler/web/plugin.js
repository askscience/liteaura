import {
  segmented, searchBar, toolButton, iconButton, button, input, chip, listItem, toggleRow,
  emptyState, spinner, toast, paneStack, resizeHandle, autocomplete, icon,
  confirmDialog, promptDialog, themeMode, badge,
} from '../../ui/index.js';
/**
 * The Traveler window: a map you can search, plan routes on and drive with.
 *
 * Layout (as Music, see docs/core/ui-components.md#window-layout): the window
 * bar holds the Explore | Directions | Trips | Saved switch, the place search
 * and the tools (my position, map style, settings); during navigation it
 * holds voice, overview and End instead. Below it a side panel (resizable)
 * and the map; on a phone or in a narrow window they are a pane stack with
 * the map as the floor and the panel sliding over it.
 *
 * The window is a thin client. The server does the work in Rust:
 * places (`/api/map/search`, `/api/map/reverse`, `/api/map/poi`), routes
 * with translated instructions (`/api/map/directions`, Valhalla), the
 * turn-by-turn guidance itself (`/api/navigate/guide`, `/progress`, `/stop`:
 * where you are on the route, the next maneuver, detours, the spoken lines),
 * trips and their tracks (`/api/trips`), the vector map (`/api/map/vector`)
 * and the computer's GPS (`/api/gps`). Positions come from web/js/gps.js:
 * the phone's own GPS on a phone, the computer's otherwise.
 *
 * Hand-offs (`openPluginWith('traveler', ...)`, web/js/travelerLink.js):
 * `{ place }`, `{ directions: { to, from, profile } }`, `{ navigate }` (the
 * assistant's navigate_to session) and `{ trip }`.
 */

import { apiFetch } from '../../js/api.js';
import { t, getLocale } from '../../js/i18n.js';

/** Something done, for a child's trophies (nothing on an adult's account or an older host). */
const familyEvent = (name, value) => { import('../../js/familyTrophies.js').then((m) => m.familyEvent(name, value)).catch(() => {}); };
import { openContextMenu, anchorNextMenu } from '../../js/contextMenu.js';
import {
  startGpsTracking, stopGpsTracking, getCurrentPosition, getLastKnownPosition, getGpsState,
  getGpsSource, setGpsSource, getManualPosition, setManualPosition, setHighFrequencyGps,
  requestFix, refreshActiveTrip,
} from '../../js/gps.js';
import { getSummaries, artifactBelongsTo } from '../../js/artifactStore.js';
import { openSavedArtifact } from '../../js/artifacts.js';
import { iconForArtifact, labelForArtifact } from '../../ui/index.js';
import { tripChanged } from '../../js/travelerLink.js';
import { getEffectiveTtsEngine, getTtsVoice, getTtsSpeed } from '../../js/preferences.js';
import { getVoiceLang } from '../../js/api.js';
import { createMapView, cssColor } from './mapview.js';

export const TRAVELER = 'traveler';

const m = (key, params, fallback) => t(`plugin.traveler.${key}`, params, fallback);

const STORE = {
  section: 'traveler.section',
  style: 'traveler.mapStyle',
  profile: 'traveler.profile',
  avoid: 'traveler.avoid',
  voice: 'traveler.voice',
  units: 'traveler.units',
  places: 'traveler.places',
  recent: 'traveler.recent',
  view: 'traveler.view',
};
const SECTIONS = ['explore', 'directions', 'trips', 'saved'];
const PROFILES = ['car', 'bike', 'foot'];

/** Nearby categories: an OSM tag the server allows (see nearby_poi). */
const CATEGORIES = [
  { id: 'restaurant', kind: 'restaurant', icon: 'artifacts/food', fb: 'Restaurants' },
  { id: 'cafe', kind: 'cafe', icon: 'artifacts/food', fb: 'Cafés' },
  { id: 'bar', kind: 'bar', icon: 'artifacts/nightlife', fb: 'Bars' },
  { id: 'hotel', kind: 'tourism=hotel', icon: 'ui/home', fb: 'Hotels' },
  { id: 'museum', kind: 'tourism=museum', icon: 'insights/place-museum', fb: 'Museums' },
  { id: 'sights', kind: 'tourism=attraction', icon: 'artifacts/monument', fb: 'Sights' },
  { id: 'fuel', kind: 'fuel', icon: 'ui/car', fb: 'Fuel' },
  { id: 'parking', kind: 'parking', icon: 'ui/car', fb: 'Parking' },
  { id: 'pharmacy', kind: 'pharmacy', icon: 'ui/plus', fb: 'Pharmacies' },
  { id: 'supermarket', kind: 'shop=supermarket', icon: 'ui/archive', fb: 'Supermarkets' },
];

/* ── Storage and API ────────────────────────────────────────── */

function load(key, fallback) {
  try {
    const raw = localStorage.getItem(key);
    return raw == null ? fallback : JSON.parse(raw);
  } catch (_) {
    return fallback;
  }
}

function save(key, value) {
  try {
    if (value == null) localStorage.removeItem(key);
    else localStorage.setItem(key, JSON.stringify(value));
  } catch (_) { /* kept in memory only */ }
}

async function get(path) {
  const res = await apiFetch(path);
  return res?.data ?? res;
}

async function send(path, body = {}, method = 'POST') {
  const res = await apiFetch(path, { method, body: JSON.stringify(body) });
  return res?.data ?? res;
}

const qs = (params) => Object.entries(params)
  .filter(([, v]) => v !== undefined && v !== null && v !== '')
  .map(([k, v]) => `${k}=${encodeURIComponent(v)}`)
  .join('&');

const lang = () => (getLocale() || 'en').split('-')[0];

/* ── Formatting (presentation only) ─────────────────────────── */

function useMiles() {
  const pref = load(STORE.units, 'auto');
  if (pref === 'mi') return true;
  if (pref === 'km') return false;
  // Miles only where the interface speaks English and the region drives in them.
  const loc = getLocale() || 'en';
  if (!loc.startsWith('en')) return false;
  const region = (loc.split('-')[1] || (navigator.language || '').split('-')[1] || '').toUpperCase();
  return ['US', 'GB', 'LR', 'MM'].includes(region);
}

function num(value, unit, digits = 0) {
  try {
    return new Intl.NumberFormat(getLocale(), { style: 'unit', unit, unitDisplay: 'short', maximumFractionDigits: digits }).format(value);
  } catch (_) {
    return `${value.toFixed(digits)} ${unit}`;
  }
}

export function formatDistance(meters) {
  if (!Number.isFinite(meters)) return '';
  if (useMiles()) {
    const ft = meters * 3.28084;
    if (ft < 1000) return num(Math.round(ft / 50) * 50 || Math.round(ft), 'foot');
    const mi = meters / 1609.344;
    return num(mi, 'mile', mi < 10 ? 1 : 0);
  }
  if (meters < 1000) return num(meters < 100 ? Math.round(meters / 5) * 5 : Math.round(meters / 10) * 10, 'meter');
  const km = meters / 1000;
  return num(km, 'kilometer', km < 10 ? 1 : 0);
}

export function formatDuration(seconds) {
  if (!Number.isFinite(seconds)) return '';
  const min = Math.max(1, Math.round(seconds / 60));
  if (min < 60) return num(min, 'minute');
  const h = Math.floor(min / 60);
  const rest = min % 60;
  return rest ? `${num(h, 'hour')} ${num(rest, 'minute')}` : num(h, 'hour');
}

function formatClock(date) {
  try {
    return new Intl.DateTimeFormat(getLocale(), { hour: '2-digit', minute: '2-digit' }).format(date);
  } catch (_) {
    return date.toTimeString().slice(0, 5);
  }
}

function formatDate(value) {
  if (!value) return '';
  const d = new Date(String(value).replace(' ', 'T') + (String(value).includes('Z') ? '' : 'Z'));
  if (Number.isNaN(d.getTime())) return String(value);
  try {
    return new Intl.DateTimeFormat(getLocale(), { day: 'numeric', month: 'short', year: 'numeric' }).format(d);
  } catch (_) {
    return d.toDateString();
  }
}

function coords(p) {
  return `${p.lat.toFixed(5)}, ${p.lon.toFixed(5)}`;
}

/** The icon for a maneuver (`kind`/`modifier` from the server's steps). */
export function maneuverIcon(step) {
  const kind = step?.kind || 'continue';
  const mod = step?.modifier || '';
  const side = mod.includes('left') ? 'left' : mod.includes('right') ? 'right' : '';
  switch (kind) {
    case 'depart': return 'ui/location-arrow';
    case 'arrive': return 'ui/flag';
    case 'roundabout': return 'ui/roundabout';
    case 'ferry': return 'ui/ferry';
    case 'uturn': return 'ui/u-turn';
    case 'merge': return 'ui/merge';
    case 'turn': return side ? `ui/turn-${side}` : 'ui/arrow-up';
    case 'slight':
    case 'stay': return side ? `ui/turn-slight-${side}` : 'ui/arrow-up';
    case 'sharp': return side ? `ui/turn-sharp-${side}` : 'ui/arrow-up';
    case 'ramp': return side ? `ui/ramp-${side}` : 'ui/arrow-up';
    default: return 'ui/arrow-up';
  }
}

/** A place in the window's shape: `{ lat, lon, name, address }`. */
function placeFrom(raw) {
  if (!raw) return null;
  const lat = Number(raw.lat);
  const lon = Number(raw.lon);
  if (!Number.isFinite(lat) || !Number.isFinite(lon)) return null;
  const display = raw.display_name || raw.address || '';
  const name = raw.name || display.split(',')[0] || coords({ lat, lon });
  const address = display && display !== name
    ? display.replace(new RegExp(`^${name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')},\\s*`), '')
    : '';
  return { lat, lon, name, address, category: raw.category || null };
}

/* ── State ──────────────────────────────────────────────────── */

const ui = {
  section: SECTIONS.includes(load(STORE.section, 'explore')) ? load(STORE.section, 'explore') : 'explore',
  page: null,          // 'settings' | { trip } | null
  place: null,
  results: null,       // { title, items } search or nearby results
  category: null,
  here: null,          // reverse-geocoded current position { key, place }
};

const dir = {
  from: null,          // null = my position
  to: null,
  profile: PROFILES.includes(load(STORE.profile, 'car')) ? load(STORE.profile, 'car') : 'car',
  avoid: { tolls: false, highways: false, ferries: false, ...load(STORE.avoid, {}) },
  routes: [],
  selected: 0,
  lang: 'en',
  loading: false,
  error: null,
  seq: 0,
};

const nav = {
  active: false,
  route: null,
  destination: null,
  profile: 'car',
  lang: 'en',
  progress: null,
  follow: true,
  inFlight: false,
  arrivedAt: 0,
  rerouting: false,
};

const trips = { list: null, active: null, track: null, stats: null };

let tileEl = null;
let barEl = null;
let bodyEl = null;
let panelEl = null;
let headEl = null;
let headTitleEl = null;
let backBtn = null;
let scrollEl = null;
let stageEl = null;
let mapEl = null;
let peekEl = null;
let bannerEl = null;
let infoEl = null;
let controlsEl = null;
let compassBtn = null;
let recenterBtn = null;
let sectionSwitch = null;
let search = null;
let searchAc = null;
let locateBtn = null;
let styleBtn = null;
let settingsBtn = null;
let voiceBtn = null;
let overviewBtn = null;
let endBtn = null;
let panes = null;
let resizer = null;
let view = null;
let viewPending = null;
let resizeObs = null;
let lastFix = null;
/** The steady position drawn on the map (null before the first answer). */
let puck = null;
let smoothing = false;
let pendingFix = null;
let lastContext = null;
let lastContextAt = 0;
let audio = null;
let mounted = false;

/* ── Map ────────────────────────────────────────────────────── */

function mapStyle() {
  const pref = load(STORE.style, 'auto');
  if (pref === 'light' || pref === 'dark' || pref === 'color') return pref;
  return canvasMode() === 'light' ? 'light' : 'dark';
}

/** The theme's canvas, from its manifest or (before that loads) from --bg. */
function canvasMode() {
  const mode = themeMode();
  if (mode) return mode;
  const bg = cssColor(getComputedStyle(document.documentElement).getPropertyValue('--bg').trim(), '#ffffff');
  const [r, g, b] = (bg.match(/\d+(\.\d+)?/g) || [255, 255, 255]).map(Number);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 140 ? 'light' : 'dark';
}

function mapColors() {
  const cs = tileEl ? getComputedStyle(tileEl) : null;
  const token = (name, fb) => cssColor(cs?.getPropertyValue(name)?.trim() || fb, fb);
  const dark = mapStyle() === 'dark';
  // A grey or black accent (the Dusk default) would draw the route like a
  // road; such accents get the usual route blue instead.
  const routeInk = (c) => {
    const [r, g, b] = (c.match(/\d+(\.\d+)?/g) || [0, 0, 0]).map(Number);
    return Math.max(r, g, b) - Math.min(r, g, b) < 40 ? (dark ? '#4c8dff' : '#1a73e8') : c;
  };
  const accent = routeInk(token('--accent', '#3b82f6'));
  tileEl?.style.setProperty('--traveler-ink', accent);
  return {
    accent,
    accent2: routeInk(token('--accent-2', '#a855f7')),
    casing: dark ? 'rgba(10, 12, 16, 0.85)' : '#ffffff',
    alt: dark ? '#6b7483' : '#9aa3b2',
  };
}

function initialCenter() {
  const fix = getCurrentPosition() || getLastKnownPosition();
  if (fix) return { center: [fix.lon, fix.lat], zoom: 14 };
  const saved = load(STORE.view, null);
  if (saved?.center) return saved;
  return { center: [12.5, 42.5], zoom: 4.5 };
}

async function ensureMap() {
  if (view || viewPending || !mapEl?.isConnected) return viewPending;
  const start = initialCenter();
  viewPending = createMapView(mapEl, {
    style: mapStyle(),
    colors: mapColors(),
    center: start.center,
    zoom: start.zoom,
    onClick: (p) => onMapClick(p),
    onContextMenu: (p) => { lastContext = p; lastContextAt = Date.now(); },
    onLongPress: (p) => void showPlaceAt(p),
    onUserMove: () => { if (nav.active && nav.follow) setFollow(false); },
    onRoutePick: (i) => selectRoute(i),
    onRotate: (b) => paintCompass(b),
    // The whole Earth in view counts for a child's "Astronaut".
    onZoomEnd: (z) => { if (z <= 2.2) familyEvent('earth_view'); },
  }).then((v) => {
    if (!mounted || !mapEl?.isConnected) { v.destroy(); return null; }
    view = v;
    tileEl?.classList.toggle('traveler-tile--raster', v.kind === 'raster');
    redrawMap();
    // A fix that came while the map was loading: open on it.
    const fix = lastFix || getCurrentPosition();
    if (fix && !nav.active && !ui.place && !dir.routes.length) v.flyTo({ center: [fix.lon, fix.lat], zoom: 15, duration: 0 });
    return v;
  }).catch((err) => {
    console.warn('[traveler] map failed', err);
    mapEl.replaceChildren(emptyState({ icon: 'ui/warning', title: m('map.failed', null, 'The map could not load') }));
    return null;
  }).finally(() => { viewPending = null; });
  return viewPending;
}

function redrawMap() {
  if (!view) return;
  view.setColors(mapColors());
  const routes = nav.active ? [nav.route] : dir.routes;
  view.setRoutes(routes, nav.active ? 0 : dir.selected);
  view.setTrack(ui.section === 'trips' ? trips.track || [] : []);
  view.setPlace(nav.active ? nav.destination : (ui.place || (ui.section === 'directions' ? dir.to : null)));
  view.setPois(!nav.active && ui.section === 'explore' && ui.results?.pois ? ui.results.items : [], (p) => showPlace(p, { fly: false }));
  view.setPosition(puck || (lastFix ? rawPuck(lastFix) : null));
}

/* ── Position: the server steadies every raw report (shiny_osm::smooth);
   the map draws what it answers ── */

function rawReport(fix) {
  const n = (v) => (Number.isFinite(v) ? v : undefined);
  return { lat: fix.lat, lon: fix.lon, accuracy: n(fix.accuracy), speed: n(fix.speed), heading: n(fix.heading) };
}

/** The raw fix as drawn when the server cannot steady it. */
function rawPuck(fix) {
  return { ...fix, heading: Number.isFinite(fix.heading) ? fix.heading : null };
}

async function steadyFix(fix) {
  if (smoothing) { pendingFix = fix; return; }
  smoothing = true;
  try {
    const s = await send('/api/gps/smooth', rawReport(fix));
    if (s && !nav.active) puck = { ...fix, lat: s.lat, lon: s.lon, heading: s.heading ?? null, speed: s.speed, accuracy: s.accuracy, still: s.still };
  } catch (_) {
    if (!nav.active) puck = rawPuck(fix);
  } finally {
    smoothing = false;
  }
  if (!nav.active) view?.setPosition(puck);
  if (pendingFix) {
    const next = pendingFix;
    pendingFix = null;
    if (nav.active) void report(next);
    else void steadyFix(next);
  }
}

function fitRoute(route) {
  if (!view || !route?.bbox) return;
  const b = route.bbox;
  view.fit([[b[0], b[1]], [b[2], b[3]]], { padding: mapPadding() });
}

function mapPadding() {
  const h = stageEl?.clientHeight || 600;
  return Math.max(40, Math.min(90, Math.round(h * 0.12)));
}

function onMapClick(p) {
  if (nav.active) return;
  if (ui.place) {
    ui.place = null;
    renderPanel();
    redrawMap();
    renderPeek();
    return;
  }
  if (ui.section === 'directions' && !dir.to) {
    void setDirectionsEnd('to', p);
  }
}

function paintCompass(bearing) {
  if (!compassBtn) return;
  const off = Math.abs(bearing) > 1;
  compassBtn.hidden = !off && !nav.active;
  const glyph = compassBtn.querySelector('.ui-icon');
  if (glyph) glyph.style.transform = `rotate(${-bearing}deg)`;
}

/* ── Places ─────────────────────────────────────────────────── */

async function searchPlaces(q, { signal, limit = 6 } = {}) {
  const res = await apiFetch(`/api/map/search?${qs({ q, limit })}`, { signal });
  return (res?.data || []).map(placeFrom).filter(Boolean);
}

async function reverse(p) {
  try {
    const d = await get(`/api/map/reverse?${qs({ lat: p.lat, lon: p.lon })}`);
    return placeFrom({ ...d, lat: p.lat, lon: p.lon }) || placeFrom(p);
  } catch (_) {
    return { lat: p.lat, lon: p.lon, name: coords(p), address: '' };
  }
}

function remember(place) {
  const list = load(STORE.recent, []).filter((p) => !(Math.abs(p.lat - place.lat) < 1e-5 && Math.abs(p.lon - place.lon) < 1e-5));
  list.unshift({ lat: place.lat, lon: place.lon, name: place.name, address: place.address || '' });
  save(STORE.recent, list.slice(0, 8));
}

function savedPlaces() {
  return load(STORE.places, []).map(placeFrom).filter(Boolean);
}

function isSaved(place) {
  return !!place && savedPlaces().some((p) => Math.abs(p.lat - place.lat) < 1e-5 && Math.abs(p.lon - place.lon) < 1e-5);
}

function toggleSaved(place) {
  const list = savedPlaces();
  const at = list.findIndex((p) => Math.abs(p.lat - place.lat) < 1e-5 && Math.abs(p.lon - place.lon) < 1e-5);
  if (at >= 0) list.splice(at, 1);
  else list.unshift(place);
  save(STORE.places, list);
  if (at < 0) familyEvent('place', `${place.lat.toFixed(4)},${place.lon.toFixed(4)}`);
  toast(at >= 0 ? m('toast.unsaved', null, 'Removed from saved places') : m('toast.saved', null, 'Place saved'));
}

function showPlace(raw, { fly = true, section = true } = {}) {
  const place = placeFrom(raw);
  if (!place) return;
  ui.place = place;
  remember(place);
  // The server finds the continent from the coordinates ("Globetrotter").
  familyEvent('continent', `${place.lat.toFixed(2)},${place.lon.toFixed(2)}`);
  if (section && ui.section !== 'explore' && !nav.active) applySection('explore');
  ui.page = null;
  renderPanel();
  redrawMap();
  renderPeek();
  if (fly && view) view.flyTo({ center: [place.lon, place.lat], zoom: Math.max(view.zoom(), 15) });
}

async function showPlaceAt(p) {
  if (nav.active) return;
  const place = await reverse(p);
  if (mounted) showPlace(place, { fly: false });
}

async function showNearby(cat) {
  const center = view?.center() || getCurrentPosition();
  if (!center) return;
  ui.category = cat.id;
  ui.results = { title: m(`category.${cat.id}`, null, cat.fb), items: [], pois: true, loading: true };
  ui.place = null;
  renderPanel();
  try {
    const list = await get(`/api/map/poi?${qs({ lat: center.lat, lon: center.lon, radius: 1500, amenity: cat.kind })}`);
    if (ui.category !== cat.id) return;
    ui.results = { ...ui.results, items: (list || []).map(placeFrom).filter(Boolean), loading: false };
  } catch (_) {
    if (ui.category !== cat.id) return;
    ui.results = { ...ui.results, items: [], loading: false, error: true };
  }
  renderPanel();
  redrawMap();
}

async function runSearch(q) {
  if (!q) return;
  ui.results = { title: q, items: [], loading: true };
  ui.category = null;
  ui.place = null;
  if (ui.section !== 'explore') applySection('explore');
  renderPanel();
  panes?.show('panel');
  try {
    const items = await searchPlaces(q, { limit: 12 });
    ui.results = { title: q, items, loading: false, pois: true };
  } catch (_) {
    ui.results = { title: q, items: [], loading: false, error: true };
  }
  renderPanel();
  redrawMap();
  const b = ui.results.items.length ? ui.results.items : null;
  if (b && view) {
    if (b.length === 1) view.flyTo({ center: [b[0].lon, b[0].lat], zoom: 15 });
    else view.fit(bounds(b.map((p) => [p.lon, p.lat])), { padding: mapPadding() });
  }
}

function bounds(points) {
  let w = Infinity, s = Infinity, e = -Infinity, n = -Infinity;
  for (const [x, y] of points) { w = Math.min(w, x); e = Math.max(e, x); s = Math.min(s, y); n = Math.max(n, y); }
  return Number.isFinite(w) ? [[w, s], [e, n]] : null;
}

/* ── Directions ─────────────────────────────────────────────── */

function myPosition() {
  const fix = lastFix || getCurrentPosition();
  return fix ? { lat: fix.lat, lon: fix.lon, name: m('dir.myPosition', null, 'Your position') } : null;
}

async function setDirectionsEnd(which, raw) {
  const place = raw?.name ? placeFrom(raw) : await reverse(raw);
  dir[which] = place;
  if (ui.section !== 'directions') applySection('directions');
  renderPanel();
  void computeRoutes();
}

function openDirections({ to = null, from = null, profile = null } = {}) {
  if (to) dir.to = placeFrom(to);
  dir.from = from ? placeFrom(from) : null;
  if (PROFILES.includes(profile)) { dir.profile = profile; save(STORE.profile, profile); }
  ui.place = null;
  applySection('directions');
  ui.page = null;
  renderPanel();
  renderPeek();
  panes?.show('panel');
  void computeRoutes();
}

function avoidList() {
  return Object.entries(dir.avoid).filter(([, on]) => on).map(([k]) => k).join(',');
}

async function computeRoutes() {
  const seq = ++dir.seq;
  dir.routes = [];
  dir.error = null;
  const from = dir.from || myPosition();
  if (!dir.to || !from) {
    dir.loading = false;
    if (dir.to && !from) dir.error = m('dir.noPosition', null, 'Your position is not known yet. Pick a starting point.');
    renderPanel();
    redrawMap();
    return;
  }
  dir.loading = true;
  renderPanel();
  try {
    const d = await get(`/api/map/directions?${qs({
      from_lat: from.lat, from_lon: from.lon, to_lat: dir.to.lat, to_lon: dir.to.lon,
      profile: dir.profile, lang: lang(), alternatives: 2, avoid: avoidList(),
      units: useMiles() ? 'mi' : 'km',
    })}`);
    if (seq !== dir.seq) return;
    dir.routes = d?.routes || [];
    dir.lang = d?.instructions_lang || lang();
    dir.selected = 0;
    if (dir.routes.length) familyEvent('route');
    if (!dir.routes.length) dir.error = m('dir.noRoute', null, 'No route found between these places.');
  } catch (_) {
    if (seq !== dir.seq) return;
    dir.error = m('dir.failed', null, 'Directions are not available right now.');
  }
  dir.loading = false;
  renderPanel();
  redrawMap();
  if (dir.routes[0]) fitRoute(dir.routes[0]);
}

function selectRoute(i) {
  if (nav.active || !dir.routes[i]) return;
  dir.selected = i;
  renderPanel();
  redrawMap();
}

function swapEnds() {
  const from = dir.from;
  dir.from = dir.to;
  dir.to = from || myPosition();
  if (dir.to?.name === m('dir.myPosition', null, 'Your position') && !dir.from) dir.to = null;
  renderPanel();
  void computeRoutes();
}

/* ── Navigation (the server follows the route; this draws it) ── */

async function startNavigation(body) {
  const from = body.from || myPosition() || (await requestFix({ timeoutMs: 8000 }));
  if (!from && body.route_index == null) {
    toast(m('nav.noPosition', null, 'Waiting for your position to start'), { type: 'error' });
    return;
  }
  let guide;
  try {
    guide = await send('/api/navigate/guide', {
      ...body,
      from: from ? { lat: from.lat, lon: from.lon } : undefined,
      lang: lang(),
      avoid: avoidList(),
    });
  } catch (_) {
    toast(m('nav.failed', null, 'Navigation could not start'), { type: 'error' });
    return;
  }
  enterNavigation(guide);
}

function enterNavigation(guide) {
  if (!guide?.route) return;
  nav.active = true;
  nav.route = guide.route;
  nav.destination = placeFrom(guide.destination) || placeFrom({ lat: guide.route.geometry.at(-1)?.[1], lon: guide.route.geometry.at(-1)?.[0] });
  nav.profile = guide.profile || 'car';
  nav.lang = guide.instructions_lang || lang();
  nav.progress = guide.progress || null;
  nav.follow = true;
  nav.arrivedAt = 0;
  nav.rerouting = false;
  document.body.dataset.travelerNavigating = '1';
  setHighFrequencyGps(true);
  startGpsTracking();
  panes?.reset();
  tileEl?.classList.add('traveler-tile--nav');
  syncBar();
  renderPanel();
  renderNav();
  renderPeek();
  redrawMap();
  if (lastFix) void report(lastFix);
  else fitRoute(nav.route);
}

async function endNavigation({ silent = false } = {}) {
  if (!nav.active) return;
  nav.active = false;
  nav.route = null;
  nav.progress = null;
  delete document.body.dataset.travelerNavigating;
  setHighFrequencyGps(false);
  stopVoice();
  tileEl?.classList.remove('traveler-tile--nav');
  try { await send('/api/navigate/stop', {}); } catch (_) { /* gone with the server */ }
  if (!mounted) return;
  syncBar();
  renderNav();
  renderPanel();
  redrawMap();
  view?.resetNorth();
  if (!silent && dir.routes[dir.selected]) fitRoute(dir.routes[dir.selected]);
}

async function report(fix) {
  if (!nav.active) return;
  // One report at a time; the newest waiting one goes next (none is lost to
  // the server's filter for long).
  if (nav.inFlight) { nav.pending = fix; return; }
  nav.inFlight = true;
  try {
    const p = await send('/api/navigate/progress', rawReport(fix));
    if (!nav.active || !p) return;
    const stepChanged = p.step_index !== nav.progress?.step_index;
    if (p.route) nav.route = p.route;
    nav.rerouting = !!p.rerouting || (p.off_route && !p.route);
    nav.progress = p;
    if (p.speak) say(p.speak);
    if (p.arrived && !nav.arrivedAt) {
      nav.arrivedAt = Date.now();
      setTimeout(() => { if (nav.active && nav.arrivedAt) void endNavigation({ silent: true }); }, 15000);
    }
    renderNav();
    if (p.route) redrawMap();
    if (p.route || stepChanged) renderPanel();
    const at = p.position || rawPuck(fix);
    puck = { ...fix, ...at, accuracy: fix.accuracy };
    view?.setPosition(puck);
    if (nav.follow && view) {
      view.follow(puck, {
        bearing: puck.heading ?? view.bearing?.() ?? 0,
        zoom: (puck.speed ?? 0) > 20 ? 15.5 : 17,
        offsetY: Math.round((stageEl?.clientHeight || 600) * 0.22),
      });
    }
  } catch (err) {
    if (err?.status === 404) {
      // The server lost the session (restarted): start it again to the same place.
      const dest = nav.destination;
      nav.active = false;
      if (dest) void startNavigation({ to: dest, profile: nav.profile });
    }
  } finally {
    nav.inFlight = false;
  }
  if (nav.pending) {
    const next = nav.pending;
    nav.pending = null;
    void report(next);
  }
}

function setFollow(on) {
  nav.follow = on;
  if (recenterBtn) recenterBtn.hidden = on || !nav.active;
  if (locateBtn) locateBtn.hidden = nav.active;
  if (on && lastFix) void report(lastFix);
}

function showOverview() {
  setFollow(false);
  view?.resetNorth();
  fitRoute(nav.route);
}

/* Voice: the server's TTS in the instructions' language, else the browser's. */

function voiceOn() { return load(STORE.voice, true) !== false; }

function stopVoice() {
  try { audio?.pause(); } catch (_) { /* gone */ }
  audio = null;
  try { window.speechSynthesis?.cancel(); } catch (_) { /* none */ }
}

async function say(text) {
  if (!voiceOn() || !text) return;
  stopVoice();
  const engine = getEffectiveTtsEngine();
  const sameLang = (getVoiceLang() || '').split('-')[0] === nav.lang;
  try {
    const blob = await apiFetch('/api/tts', {
      method: 'POST',
      body: JSON.stringify({ text, lang: nav.lang, engine, voice: sameLang ? getTtsVoice(engine) || undefined : undefined, speed: getTtsSpeed() }),
      responseType: 'blob',
    });
    const url = URL.createObjectURL(blob);
    const a = new Audio(url);
    audio = a;
    a.onended = a.onerror = () => URL.revokeObjectURL(url);
    await a.play();
  } catch (_) {
    try {
      const u = new SpeechSynthesisUtterance(text);
      u.lang = nav.lang;
      window.speechSynthesis?.speak(u);
    } catch (__) { /* no voice at all */ }
  }
}

function toggleVoice() {
  save(STORE.voice, !voiceOn());
  if (!voiceOn()) stopVoice();
  syncBar();
}

/* ── Trips ──────────────────────────────────────────────────── */

async function loadTrips() {
  try {
    const list = await get('/api/trips');
    trips.list = Array.isArray(list) ? list : [];
    trips.active = trips.list.find((tr) => tr.status === 'active') || null;
  } catch (_) {
    trips.list = [];
  }
  if (ui.section === 'trips') renderPanel();
}

async function openTrip(trip) {
  ui.page = { trip };
  trips.track = null;
  trips.stats = null;
  renderPanel();
  panes?.show('panel');
  try {
    const [points, stats] = await Promise.all([
      get(`/api/trips/${encodeURIComponent(trip.id)}/route`),
      get(`/api/trips/${encodeURIComponent(trip.id)}/stats`).catch(() => null),
    ]);
    if (ui.page?.trip?.id !== trip.id) return;
    trips.track = (points || []).map((p) => [p.lon, p.lat]);
    trips.stats = stats;
  } catch (_) {
    trips.track = [];
  }
  renderPanel();
  redrawMap();
  if (trips.track?.length > 1) view?.fit(bounds(trips.track), { padding: mapPadding() });
}

async function newTrip() {
  const name = await promptDialog(m('trip.namePrompt', null, 'Name of the trip'), '');
  if (!name?.trim()) return;
  try {
    const trip = await send('/api/trips', { name: name.trim() });
    await send(`/api/trips/${encodeURIComponent(trip.id)}/start`, {});
    await refreshActiveTrip();
    startGpsTracking();
    tripChanged(trip);
    toast(m('trip.started', null, 'Trip started: your route is being recorded'));
  } catch (_) {
    toast(m('trip.failed', null, 'The trip could not be saved'), { type: 'error' });
  }
  await loadTrips();
}

async function endTrip(trip) {
  if (!(await confirmDialog(m('trip.endConfirm', { name: trip.name }, `End "${trip.name}"?`)))) return;
  try {
    await send(`/api/trips/${encodeURIComponent(trip.id)}/end`, {});
    await refreshActiveTrip();
    tripChanged(trip);
  } catch (_) {
    toast(m('trip.failed', null, 'The trip could not be saved'), { type: 'error' });
  }
  await loadTrips();
  if (ui.page?.trip?.id === trip.id) ui.page = { trip: trips.list?.find((x) => x.id === trip.id) || trip };
  renderPanel();
}

async function startTrip(trip) {
  try {
    await send(`/api/trips/${encodeURIComponent(trip.id)}/start`, {});
    await refreshActiveTrip();
    startGpsTracking();
    tripChanged(trip);
  } catch (_) {
    toast(m('trip.failed', null, 'The trip could not be saved'), { type: 'error' });
  }
  await loadTrips();
  renderPanel();
}

/* ── Window bar ─────────────────────────────────────────────── */

function buildBar() {
  barEl = document.createElement('div');
  barEl.className = 'traveler-bar';
  barEl.dataset.windowBar = '';
  sectionSwitch = segmented({
    label: m('title', null, 'Traveler'),
    options: [
      { value: 'explore', label: m('section.explore', null, 'Explore'), icon: 'ui/compass' },
      { value: 'directions', label: m('section.directions', null, 'Directions'), icon: 'ui/route' },
      { value: 'trips', label: m('section.trips', null, 'Trips'), icon: 'ui/flag' },
      { value: 'saved', label: m('section.saved', null, 'Saved'), icon: 'ui/star' },
    ],
    value: ui.section,
    onChange: (v) => setSection(v),
  });
  sectionSwitch.classList.add('traveler-sections');
  sectionSwitch.dataset.keep = '';
  search = searchBar({
    placeholder: m('search.placeholder', null, 'Search places and addresses'),
    onClear: () => { ui.results = null; ui.category = null; renderPanel(); redrawMap(); },
  });
  search.classList.add('traveler-search');
  searchAc = autocomplete(search.input, {
    source: (q, { signal }) => searchPlaces(q, { signal }),
    render: (p) => ({ title: p.name, sub: p.address }),
    onPick: (p) => {
      search.input.value = p.name;
      searchAc?.close();
      showPlace(p);
      panes?.show('panel');
    },
    minChars: 3,
    label: m('search.placeholder', null, 'Search places and addresses'),
  });
  search.input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !searchAc?.isOpen()) {
      e.preventDefault();
      void runSearch(search.input.value.trim());
    }
  });
  styleBtn = toolButton('ui/layers', m('action.mapStyle', null, 'Map style'), (e) => openStyleMenu(e.currentTarget));
  settingsBtn = toolButton('ui/settings', m('settings.title', null, 'Settings'), () => openSettings());
  voiceBtn = toolButton('ui/volume', m('nav.voice', null, 'Voice guidance'), () => toggleVoice());
  overviewBtn = toolButton('ui/route', m('nav.overview', null, 'Route overview'), () => showOverview());
  endBtn = button({ icon: 'ui/close', label: m('nav.end', null, 'End'), variant: 'danger', onClick: () => void endNavigation() });
  endBtn.dataset.keep = '';
  barEl.append(sectionSwitch, search, styleBtn, settingsBtn, voiceBtn, overviewBtn, endBtn);
  syncBar();
  return barEl;
}

function syncBar() {
  if (!barEl) return;
  const on = nav.active;
  sectionSwitch.hidden = on;
  search.hidden = on;
  styleBtn.hidden = on;
  settingsBtn.hidden = on;
  voiceBtn.hidden = !on;
  overviewBtn.hidden = !on;
  endBtn.hidden = !on;
  voiceBtn.setAttribute('aria-pressed', String(voiceOn()));
  voiceBtn.classList.toggle('is-off', !voiceOn());
  barEl.__compact?.refresh?.();
}

function openStyleMenu(anchor) {
  const pref = load(STORE.style, 'auto');
  const pick = (v) => () => {
    save(STORE.style, v);
    view?.setStyle(mapStyle());
    view?.setColors(mapColors());
    if (ui.page === 'settings') renderPanel();
  };
  if (anchor?.getBoundingClientRect) anchorNextMenu(anchor.getBoundingClientRect());
  const r = anchor?.getBoundingClientRect?.() || { left: 0, bottom: 0 };
  openContextMenu(styleEntries(pref, pick), r.left, r.bottom + 4);
}

function styleEntries(pref, pick) {
  return [
    { type: 'item', label: m('style.auto', null, 'Automatic (follows the theme)'), icon: 'ui/contrast', checked: pref === 'auto', onClick: pick('auto') },
    { type: 'item', label: m('style.light', null, 'Light'), icon: 'ui/brightness', checked: pref === 'light', onClick: pick('light') },
    { type: 'item', label: m('style.dark', null, 'Dark'), icon: 'ui/contrast', checked: pref === 'dark', onClick: pick('dark') },
    { type: 'item', label: m('style.color', null, 'Colour'), icon: 'ui/palette', checked: pref === 'color', onClick: pick('color') },
  ];
}

async function locate() {
  const fix = lastFix || (await requestFix({ timeoutMs: 10000 }));
  if (!fix) {
    toast(gpsStatusText(), { type: 'error' });
    return;
  }
  view?.flyTo({ center: [fix.lon, fix.lat], zoom: Math.max(view.zoom(), 15), bearing: 0, pitch: 0 });
}

/* ── Sections and pages ─────────────────────────────────────── */

function applySection(section) {
  ui.section = SECTIONS.includes(section) ? section : 'explore';
  save(STORE.section, ui.section);
  sectionSwitch?.setValue(ui.section, { silent: true });
  tileEl?.classList.toggle('traveler-tile--directions', ui.section === 'directions');
}

function setSection(section) {
  applySection(section);
  ui.page = null;
  if (section === 'trips') void loadTrips();
  if (section !== 'trips') trips.track = null;
  renderPanel();
  redrawMap();
  renderPeek();
  panes?.show('panel');
  if (section === 'directions' && dir.routes[dir.selected]) fitRoute(dir.routes[dir.selected]);
}

function openSettings() {
  ui.page = 'settings';
  renderPanel();
  panes?.show('panel');
}

function closePage() {
  if (ui.page && typeof ui.page === 'object' && ui.page.trip) {
    trips.track = null;
    redrawMap();
  }
  ui.page = null;
  renderPanel();
}

/* ── Panel ──────────────────────────────────────────────────── */

function el(tag, className, text) {
  const n = document.createElement(tag);
  if (className) n.className = className;
  if (text != null) n.textContent = text;
  return n;
}

function setHead(title) {
  if (!headEl) return;
  headTitleEl.textContent = title || '';
  backBtn.hidden = !title;
  headEl.classList.toggle('has-title', !!title);
}

function renderPanel() {
  if (!scrollEl) return;
  scrollEl.replaceChildren();
  if (nav.active) { setHead(''); renderNavSteps(); return; }
  if (ui.page === 'settings') { setHead(m('settings.title', null, 'Settings')); renderSettings(); return; }
  if (ui.page?.trip) { setHead(ui.page.trip.name); renderTrip(ui.page.trip); return; }
  setHead('');
  if (ui.section === 'explore') renderExplore();
  else if (ui.section === 'directions') renderDirections();
  else if (ui.section === 'trips') renderTrips();
  else renderSaved();
}

function group(title, ...children) {
  const box = el('section', 'traveler-group');
  if (title) box.append(el('h3', 'traveler-group-title', title));
  box.append(...children.filter(Boolean));
  return box;
}

function placeRow(p, { onClick, trailing } = {}) {
  const row = listItem({
    leading: 'ui/pin',
    title: p.name,
    subtitle: [p.address, distanceFromMe(p)].filter(Boolean).join(' · '),
    onClick: onClick || (() => showPlace(p)),
    trailing,
  });
  row.classList.add('traveler-row');
  return row;
}

function distanceFromMe(p) {
  const me = lastFix;
  if (!me) return '';
  const R = 6371000;
  const rad = (d) => (d * Math.PI) / 180;
  const a = Math.sin(rad(p.lat - me.lat) / 2) ** 2 + Math.cos(rad(me.lat)) * Math.cos(rad(p.lat)) * Math.sin(rad(p.lon - me.lon) / 2) ** 2;
  return formatDistance(2 * R * Math.asin(Math.sqrt(a)));
}

function renderExplore() {
  if (ui.place) { renderPlaceCard(ui.place); return; }
  const chips = el('div', 'traveler-chips');
  for (const cat of CATEGORIES) {
    const c = chip({ label: m(`category.${cat.id}`, null, cat.fb), icon: cat.icon, active: ui.category === cat.id, onClick: () => void showNearby(cat) });
    chips.append(c);
  }
  scrollEl.append(chips);
  if (ui.results) {
    const r = ui.results;
    if (r.loading) scrollEl.append(el('div', 'traveler-loading'), spinnerBox());
    else if (!r.items.length) {
      scrollEl.append(emptyState({
        icon: 'ui/search',
        title: r.error ? m('search.failed', null, 'Search is not available right now') : m('search.none', null, 'Nothing found'),
        body: r.pois ? m('search.noneHint', null, 'Try another name, or move the map and search again.') : '',
      }));
    } else {
      scrollEl.append(group(r.title, ...r.items.map((p) => placeRow(p))));
    }
    return;
  }
  scrollEl.append(hereCard());
  const recent = load(STORE.recent, []).map(placeFrom).filter(Boolean);
  if (recent.length) scrollEl.append(group(m('explore.recent', null, 'Recent'), ...recent.map((p) => placeRow(p))));
  else scrollEl.append(emptyState({ icon: 'ui/compass', title: m('explore.emptyTitle', null, 'Find a place'), body: m('explore.emptyBody', null, 'Search above, pick a category, or press and hold on the map.') }));
}

function spinnerBox() {
  const box = el('div', 'traveler-spinner');
  box.append(spinner());
  return box;
}

function gpsStatusText() {
  const { state } = getGpsState();
  return {
    off: m('gps.off', null, 'Position off'),
    searching: m('gps.searching', null, 'Looking for your position'),
    live: m('gps.live', null, 'Position found'),
    manual: m('gps.manual', null, 'Position set by hand'),
    denied: m('gps.denied', null, 'Location permission denied'),
    unavailable: m('gps.unavailable', null, 'No GPS available'),
  }[state] || m('gps.searching', null, 'Looking for your position');
}

function sourceLabel(src) {
  return {
    device: m('gps.source.device', null, 'This device'),
    host: m('gps.source.host', null, 'Computer GPS'),
    manual: m('gps.source.manual', null, 'Set by hand'),
    auto: m('gps.source.auto', null, 'Automatic'),
  }[src] || '';
}

function hereCard() {
  const fix = lastFix;
  const title = fix ? (ui.here?.place?.name || m('gps.live', null, 'Position found')) : gpsStatusText();
  const sub = fix
    ? [sourceLabel(fix.source), Number.isFinite(fix.accuracy) ? `± ${formatDistance(fix.accuracy)}` : ''].filter(Boolean).join(' · ')
    : m('gps.hint', null, 'Allow location, connect a GPS, or set your position in Settings.');
  const row = listItem({
    leading: 'ui/locate',
    title,
    subtitle: sub,
    onClick: fix ? () => void showPlaceAt(fix) : () => openSettings(),
  });
  row.classList.add('traveler-row', 'traveler-here');
  if (fix) void ensureHereName(fix);
  return group(m('explore.here', null, 'You are here'), row);
}

async function ensureHereName(fix) {
  const key = `${fix.lat.toFixed(3)},${fix.lon.toFixed(3)}`;
  if (ui.here?.key === key) return;
  ui.here = { key, place: null };
  const place = await reverse(fix);
  if (ui.here?.key !== key) return;
  ui.here.place = place;
  if (mounted && ui.section === 'explore' && !ui.place && !ui.results && !ui.page && !nav.active) renderPanel();
}

function renderPlaceCard(p) {
  const card = el('article', 'traveler-place');
  const top = el('div', 'traveler-place-top');
  top.append(
    el('h2', 'traveler-place-name', p.name),
    toolButton('ui/close', m('action.close', null, 'Close'), () => { ui.place = null; renderPanel(); redrawMap(); renderPeek(); }),
  );
  card.append(top);
  if (p.address) card.append(el('p', 'traveler-place-address', p.address));
  card.append(el('p', 'traveler-place-meta', [distanceFromMe(p), coords(p)].filter(Boolean).join(' · ')));
  const actions = el('div', 'traveler-place-actions');
  actions.append(
    button({ icon: 'ui/route', label: m('action.directions', null, 'Directions'), onClick: () => openDirections({ to: p }) }),
    button({ icon: 'ui/location-arrow', label: m('action.start', null, 'Start'), variant: 'quiet', onClick: () => void startNavigation({ to: p, profile: dir.profile }) }),
    toolButton('ui/star', isSaved(p) ? m('action.unsave', null, 'Remove from saved') : m('action.save', null, 'Save'), () => { toggleSaved(p); renderPanel(); }, { className: isSaved(p) ? 'is-active' : '' }),
    toolButton('ui/copy', m('action.copyCoords', null, 'Copy coordinates'), () => copyCoords(p)),
  );
  card.append(actions);
  scrollEl.append(card);
  const chips = el('div', 'traveler-chips');
  for (const cat of CATEGORIES.slice(0, 6)) {
    chips.append(chip({
      label: m(`category.${cat.id}`, null, cat.fb), icon: cat.icon,
      onClick: () => { view?.flyTo({ center: [p.lon, p.lat], zoom: 15 }); setTimeout(() => void showNearby(cat), 50); },
    }));
  }
  scrollEl.append(group(m('explore.nearby', null, 'Nearby'), chips));
}

async function copyCoords(p) {
  try {
    await navigator.clipboard.writeText(coords(p));
    toast(m('toast.copied', null, 'Coordinates copied'));
  } catch (_) { /* no clipboard */ }
}

function endField(which) {
  const value = dir[which];
  const field = input({
    placeholder: which === 'from' ? m('dir.myPosition', null, 'Your position') : m('dir.to', null, 'Where to?'),
    value: value?.name || '',
  });
  field.setAttribute('aria-label', which === 'from' ? m('dir.from', null, 'Starting point') : m('dir.to', null, 'Where to?'));
  field.classList.add('traveler-end-input');
  autocomplete(field, {
    source: (q, { signal }) => searchPlaces(q, { signal }),
    render: (p) => ({ title: p.name, sub: p.address }),
    onPick: (p) => { field.value = p.name; dir[which] = p; void computeRoutes(); },
    minChars: 3,
  });
  field.addEventListener('change', () => {
    if (!field.value.trim()) { dir[which] = null; void computeRoutes(); }
  });
  return field;
}

function renderDirections() {
  const profiles = segmented({
    label: m('dir.mode', null, 'Travel by'),
    options: [
      { value: 'car', label: m('dir.car', null, 'Car'), icon: 'ui/car' },
      { value: 'bike', label: m('dir.bike', null, 'Bike'), icon: 'ui/bike' },
      { value: 'foot', label: m('dir.foot', null, 'On foot'), icon: 'ui/walk' },
    ],
    value: dir.profile,
    onChange: (v) => { dir.profile = v; save(STORE.profile, v); void computeRoutes(); },
  });
  profiles.classList.add('traveler-profiles');
  const ends = el('div', 'traveler-ends');
  const dots = el('div', 'traveler-ends-dots');
  dots.append(el('span', 'traveler-dot traveler-dot--from'), el('span', 'traveler-dot-line'), el('span', 'traveler-dot traveler-dot--to'));
  const fields = el('div', 'traveler-ends-fields');
  fields.append(endField('from'), endField('to'));
  const swap = toolButton('ui/swap-vertical', m('dir.swap', null, 'Swap start and destination'), () => swapEnds());
  ends.append(dots, fields, swap);
  const options = el('div', 'traveler-chips traveler-avoid');
  const avoidChip = (key, fb) => chip({
    label: m(`dir.avoid.${key}`, null, fb),
    active: dir.avoid[key],
    onClick: () => { dir.avoid[key] = !dir.avoid[key]; save(STORE.avoid, dir.avoid); renderPanel(); void computeRoutes(); },
  });
  if (dir.profile === 'car') options.append(avoidChip('tolls', 'No tolls'), avoidChip('highways', 'No motorways'));
  options.append(avoidChip('ferries', 'No ferries'));
  scrollEl.append(profiles, ends, options);

  if (dir.loading) { scrollEl.append(spinnerBox()); return; }
  if (dir.error) { scrollEl.append(emptyState({ icon: 'ui/warning', title: dir.error })); return; }
  if (!dir.to) {
    scrollEl.append(emptyState({ icon: 'ui/route', title: m('dir.emptyTitle', null, 'Where to?'), body: m('dir.emptyBody', null, 'Search a destination, or tap the map.') }));
    return;
  }
  if (!dir.routes.length) return;
  const list = el('div', 'traveler-routes');
  dir.routes.forEach((r, i) => {
    const card = document.createElement('button');
    card.type = 'button';
    card.className = 'traveler-route';
    card.classList.toggle('is-selected', i === dir.selected);
    card.setAttribute('aria-pressed', String(i === dir.selected));
    const top = el('div', 'traveler-route-top');
    top.append(el('span', 'traveler-route-time', formatDuration(r.duration_s)), el('span', 'traveler-route-dist', formatDistance(r.distance_m)));
    card.append(top);
    const via = r.summary ? m('dir.via', { road: r.summary }, `via ${r.summary}`) : '';
    const sub = el('div', 'traveler-route-sub', via);
    if (i === 0 && dir.routes.length > 1) sub.prepend(badge(m('dir.fastest', null, 'Fastest'), { tone: 'accent' }));
    card.append(sub);
    card.addEventListener('click', () => selectRoute(i));
    list.append(card);
  });
  const start = button({
    icon: 'ui/location-arrow',
    label: m('action.start', null, 'Start'),
    onClick: () => void startNavigation({ route_index: dir.selected, to: dir.to, profile: dir.profile, from: dir.from || undefined }),
  });
  start.classList.add('traveler-start');
  scrollEl.append(list, start);
  const route = dir.routes[dir.selected];
  if (route?.steps?.length) scrollEl.append(group(m('dir.steps', null, 'Steps'), ...route.steps.map((s) => stepRow(s))));
}

function stepRow(s, { current = false } = {}) {
  const row = listItem({
    leading: maneuverIcon(s),
    title: s.instruction || s.street || m(`maneuver.${s.kind}`, null, s.kind),
    subtitle: s.distance_m > 0 ? formatDistance(s.distance_m) : '',
  });
  row.classList.add('traveler-step');
  row.classList.toggle('is-current', current);
  return row;
}

function renderNavSteps() {
  const route = nav.route;
  if (!route) return;
  const at = nav.progress?.step_index ?? 0;
  const head = el('div', 'traveler-nav-summary');
  head.append(
    el('div', 'traveler-nav-dest', nav.destination?.name || ''),
    el('div', 'traveler-nav-meta', [formatDuration(route.duration_s), formatDistance(route.distance_m)].join(' · ')),
  );
  scrollEl.append(head, group(m('dir.steps', null, 'Steps'), ...route.steps.slice(Math.max(0, at - 1)).map((s, i) => stepRow(s, { current: i + Math.max(0, at - 1) === at }))));
  scrollEl.scrollTop = 0;
}

function renderTrips() {
  if (trips.list == null) { scrollEl.append(spinnerBox()); return; }
  const newBtn = button({ icon: 'ui/plus', label: m('trip.new', null, 'New trip'), variant: 'quiet', onClick: () => void newTrip() });
  newBtn.classList.add('traveler-new-trip');
  scrollEl.append(newBtn);
  if (!trips.list.length) {
    scrollEl.append(emptyState({ icon: 'ui/flag', title: m('trip.emptyTitle', null, 'No trips yet'), body: m('trip.emptyBody', null, 'Start a trip and Traveler records where you go.') }));
    return;
  }
  const rows = trips.list.map((tr) => {
    const row = listItem({
      leading: tr.status === 'active' ? 'ui/record' : 'ui/flag',
      title: tr.name,
      subtitle: [tripStatus(tr), formatDate(tr.start_time || tr.created_at)].filter(Boolean).join(' · '),
      onClick: () => void openTrip(tr),
      trailing: 'ui/chevron-right',
    });
    row.classList.add('traveler-row');
    row.classList.toggle('is-active', tr.status === 'active');
    return row;
  });
  scrollEl.append(group('', ...rows));
}

function tripStatus(tr) {
  return {
    active: m('trip.status.active', null, 'Recording'),
    completed: m('trip.status.completed', null, 'Finished'),
    planned: m('trip.status.planned', null, 'Planned'),
  }[tr.status] || tr.status;
}

function renderTrip(trip) {
  const stats = trips.stats;
  const box = el('div', 'traveler-trip');
  box.append(el('p', 'traveler-place-meta', [tripStatus(trip), formatDate(trip.start_time || trip.created_at)].filter(Boolean).join(' · ')));
  if (trip.description) box.append(el('p', 'traveler-place-address', trip.description));
  if (stats) {
    const grid = el('div', 'traveler-stats');
    const stat = (value, label) => {
      const s = el('div', 'traveler-stat');
      s.append(el('span', 'traveler-stat-value', value), el('span', 'traveler-stat-label', label));
      return s;
    };
    grid.append(
      stat(formatDistance((stats.total_distance_km || 0) * 1000), m('trip.distance', null, 'Distance')),
      stat(stats.total_duration_hours ? formatDuration(stats.total_duration_hours * 3600) : '—', m('trip.duration', null, 'Duration')),
      stat(String(stats.point_count ?? 0), m('trip.points', null, 'Points')),
    );
    box.append(grid);
  } else if (trips.track == null) {
    box.append(spinnerBox());
  }
  const actions = el('div', 'traveler-place-actions');
  if (trip.status === 'active') actions.append(button({ icon: 'ui/stop', label: m('trip.end', null, 'End trip'), variant: 'danger', onClick: () => void endTrip(trip) }));
  if (trip.status === 'planned') actions.append(button({ icon: 'ui/record', label: m('trip.start', null, 'Start recording'), onClick: () => void startTrip(trip) }));
  if (actions.childElementCount) box.append(actions);
  if (trips.track && trips.track.length < 2) box.append(emptyState({ icon: 'ui/pin', title: m('trip.noTrack', null, 'No route recorded yet') }));
  scrollEl.append(box);
}

function renderSaved() {
  const places = savedPlaces();
  const cards = getSummaries().filter((s) => artifactBelongsTo(s, TRAVELER));
  if (!places.length && !cards.length) {
    scrollEl.append(emptyState({ icon: 'ui/star', title: m('saved.emptyTitle', null, 'Nothing saved yet'), body: m('saved.emptyBody', null, 'Save a place with the star, or ask the assistant to plan a trip.') }));
    return;
  }
  if (places.length) {
    scrollEl.append(group(m('saved.places', null, 'Places'), ...places.map((p) => placeRow(p, {
      trailing: iconButton({ icon: 'ui/trash', label: m('action.unsave', null, 'Remove from saved'), size: 'sm', onClick: (e) => { e.stopPropagation(); toggleSaved(p); renderPanel(); } }),
    }))));
  }
  if (cards.length) {
    scrollEl.append(group(m('saved.cards', null, 'Plans and guides'), ...cards.map((c) => {
      const row = listItem({ leading: iconForArtifact(c), title: labelForArtifact(c), subtitle: c.destination || '', onClick: () => void openSavedArtifact(c.id) });
      row.classList.add('traveler-row');
      return row;
    })));
  }
}

function renderSettings() {
  const source = getGpsSource();
  const sources = segmented({
    label: m('settings.source', null, 'Position from'),
    options: ['auto', 'device', 'host', 'manual'].map((v) => ({ value: v, label: sourceLabel(v) })),
    value: source,
    onChange: (v) => { setGpsSource(v); renderPanel(); },
  });
  sources.classList.add('traveler-wide');
  const status = el('p', 'traveler-hint', gpsStatusText());
  const manual = getManualPosition();
  const manualRow = el('div', 'traveler-place-actions');
  manualRow.append(
    button({ icon: 'ui/pin', label: m('settings.useCenter', null, 'Use the map centre'), variant: 'quiet', onClick: async () => {
      const c = view?.center();
      if (!c) return;
      const place = await reverse(c);
      setManualPosition({ lat: c.lat, lon: c.lon, name: place.name });
      renderPanel();
    } }),
  );
  if (manual) manualRow.append(iconButton({ icon: 'ui/trash', label: m('settings.clearManual', null, 'Forget this position'), onClick: () => { setManualPosition(null); renderPanel(); } }));
  scrollEl.append(group(m('settings.position', null, 'Position'), sources, status,
    el('p', 'traveler-hint', manual ? m('settings.manualAt', { place: manual.name || coords(manual) }, `Set by hand: ${manual.name || coords(manual)}`) : m('settings.manualHint', null, 'A position set by hand is used when no GPS answers.')),
    manualRow));

  const pref = load(STORE.style, 'auto');
  const styles = segmented({
    label: m('action.mapStyle', null, 'Map style'),
    options: [
      { value: 'auto', label: m('style.autoShort', null, 'Auto') },
      { value: 'light', label: m('style.light', null, 'Light') },
      { value: 'dark', label: m('style.dark', null, 'Dark') },
      { value: 'color', label: m('style.color', null, 'Colour') },
    ],
    value: pref,
    onChange: (v) => { save(STORE.style, v); view?.setStyle(mapStyle()); view?.setColors(mapColors()); },
  });
  styles.classList.add('traveler-wide');
  scrollEl.append(group(m('action.mapStyle', null, 'Map style'), styles));

  const units = segmented({
    label: m('settings.units', null, 'Distances'),
    options: [
      { value: 'auto', label: m('style.autoShort', null, 'Auto') },
      { value: 'km', label: m('settings.km', null, 'Kilometres') },
      { value: 'mi', label: m('settings.mi', null, 'Miles') },
    ],
    value: load(STORE.units, 'auto'),
    onChange: (v) => { save(STORE.units, v); },
  });
  units.classList.add('traveler-wide');
  const voice = toggleRow({
    label: m('nav.voice', null, 'Voice guidance'),
    hint: m('settings.voiceHint', null, 'Speak the next turn while navigating'),
    checked: voiceOn(),
    onChange: (on) => { save(STORE.voice, !!on); syncBar(); },
  });
  scrollEl.append(group(m('settings.navigation', null, 'Navigation'), units, voice));
}

/* ── Navigation overlay ─────────────────────────────────────── */

function renderNav() {
  if (!bannerEl) return;
  bannerEl.hidden = !nav.active;
  infoEl.hidden = !nav.active;
  if (recenterBtn) recenterBtn.hidden = !nav.active || nav.follow;
  if (locateBtn) locateBtn.hidden = nav.active;
  if (!nav.active) return;
  const route = nav.route;
  const p = nav.progress;
  const steps = route?.steps || [];
  const step = steps[p?.step_index ?? 1] || steps[0];
  bannerEl.replaceChildren();
  const glyph = el('span', 'traveler-banner-icon');
  if (nav.arrivedAt || p?.arrived) {
    glyph.append(icon('ui/flag', { size: 34 }));
    bannerEl.append(glyph, bannerText(m('nav.arrived', null, 'You have arrived'), nav.destination?.name || ''));
  } else if (nav.rerouting) {
    glyph.append(icon('ui/refresh', { size: 34 }));
    bannerEl.append(glyph, bannerText(m('nav.rerouting', null, 'Finding a new route'), ''));
  } else if (step) {
    glyph.append(icon(maneuverIcon(step), { size: 38 }));
    const dist = p ? formatDistance(p.to_maneuver_m) : formatDistance(step.distance_m);
    bannerEl.append(glyph, bannerText(dist, step.instruction || step.street || ''));
    const next = steps[(p?.step_index ?? 0) + 1];
    if (next && next.kind !== 'arrive' && step.distance_m < 250) {
      const then = el('div', 'traveler-banner-then');
      then.append(el('span', '', m('nav.then', null, 'Then')), icon(maneuverIcon(next), { size: 16 }));
      bannerEl.append(then);
    }
  }
  infoEl.replaceChildren();
  if (nav.arrivedAt || p?.arrived) {
    infoEl.append(infoStat(formatClock(new Date(nav.arrivedAt || Date.now())), m('nav.arrival', null, 'arrival')));
    return;
  }
  const arrived = !!(nav.arrivedAt || p?.arrived);
  const left = arrived ? 0 : p ? p.remaining_s : route.duration_s;
  const dist = arrived ? 0 : p ? p.remaining_m : route.distance_m;
  const eta = new Date(Date.now() + left * 1000);
  infoEl.append(
    infoStat(formatDuration(left), m('nav.left', null, 'left')),
    infoStat(formatDistance(dist), ''),
    infoStat(formatClock(eta), m('nav.arrival', null, 'arrival')),
  );
}

function bannerText(big, small) {
  const box = el('div', 'traveler-banner-text');
  box.append(el('div', 'traveler-banner-big', big));
  if (small) box.append(el('div', 'traveler-banner-small', small));
  return box;
}

function infoStat(value, label) {
  const s = el('div', 'traveler-info-stat');
  s.append(el('span', 'traveler-info-value', value));
  if (label) s.append(el('span', 'traveler-info-label', label));
  return s;
}

/* Phone peek: the chosen place over the bottom of the map while the panel is closed. */
function renderPeek() {
  if (!peekEl) return;
  const show = !!ui.place && !nav.active && !!panes?.isStacked?.() && !panes?.isOpen?.('panel');
  peekEl.hidden = !show;
  // The map's attribution sits in the bottom-right corner, where the peek
  // card goes: lift it over the card while the card shows.
  stageEl?.classList.toggle('has-peek', show);
  if (!show) return;
  peekEl.replaceChildren();
  const text = el('button', 'traveler-peek-text');
  text.type = 'button';
  text.append(el('span', 'traveler-peek-name', ui.place.name), el('span', 'traveler-peek-sub', [ui.place.address, distanceFromMe(ui.place)].filter(Boolean).join(' · ')));
  text.addEventListener('click', () => panes?.show('panel'));
  peekEl.append(text, button({ icon: 'ui/route', label: m('action.directions', null, 'Directions'), onClick: () => openDirections({ to: ui.place }) }));
  stageEl?.style.setProperty('--traveler-peek-h', `${peekEl.offsetHeight}px`);
}

/* ── Events ─────────────────────────────────────────────────── */

function onGpsUpdate(e) {
  const fix = e.detail;
  if (!fix || !Number.isFinite(fix.lat)) return;
  const first = !lastFix;
  lastFix = fix;
  if (!view) return;
  if (nav.active) { void report(fix); return; }
  void steadyFix(fix);
  if (first && !ui.place && !dir.routes.length && !ui.results) view.flyTo({ center: [fix.lon, fix.lat], zoom: 15, duration: 0 });
  if (ui.section === 'explore' && !ui.place && !ui.results && !ui.page) renderPanel();
  if (ui.section === 'directions' && dir.to && !dir.from && !dir.routes.length && !dir.loading) void computeRoutes();
}

function onGpsState() {
  if (ui.section === 'explore' && !ui.place && !ui.results && !nav.active && (!ui.page || ui.page === 'settings')) renderPanel();
}

function onTheme() {
  if (!view) return;
  view.setStyle(mapStyle());
  view.setColors(mapColors());
}

function onPreview(e) {
  const place = e.detail?.place;
  if (!tileEl || !place || nav.active) return;
  showPlace(place, { section: true });
}

function onTripChanged() {
  if (!tileEl) return;
  void loadTrips();
}

function onSessionReset() {
  if (!tileEl) return;
  void endNavigation({ silent: true });
  dir.routes = [];
  dir.to = null;
  dir.from = null;
  ui.place = null;
  ui.results = null;
  ui.page = null;
  trips.list = null;
  trips.track = null;
  renderPanel();
  redrawMap();
}

/** A hand-off from elsewhere (`openPluginWith`). */
function takeHandOff(d) {
  if (!d || !tileEl) return false;
  if (d.navigate) {
    const s = d.navigate;
    const to = { lat: Number(s.to_lat), lon: Number(s.to_lon), name: s.destination || '' };
    if (Number.isFinite(to.lat) && Number.isFinite(to.lon)) {
      void whenMap().then(() => startNavigation({ to, profile: s.profile || 'car' }));
      return true;
    }
  }
  if (d.directions?.to) { void whenMap().then(() => openDirections(d.directions)); return true; }
  if (d.place) { void whenMap().then(() => showPlace(d.place)); return true; }
  if (d.trip) {
    void whenMap().then(async () => {
      applySection('trips');
      await loadTrips();
      const trip = trips.list?.find((x) => x.id === d.trip);
      if (trip) void openTrip(trip);
    });
    return true;
  }
  return false;
}

function whenMap() {
  return view ? Promise.resolve(view) : (ensureMap() || Promise.resolve(null));
}

function onFocus(e) {
  const d = e.detail;
  if (d?.name !== TRAVELER || !tileEl) return;
  if (window.__pendingPluginFocus?.name === TRAVELER) window.__pendingPluginFocus = null;
  takeHandOff(d);
}

function pendingHandOff() {
  const p = window.__pendingPluginFocus;
  if (!p || p.name !== TRAVELER) return null;
  window.__pendingPluginFocus = null;
  return Date.now() - (p.ts || 0) < 60000 ? p : null;
}

/* ── Lifecycle ──────────────────────────────────────────────── */

function stylesheet(id, href) {
  const old = document.getElementById(id);
  if (old && old.getAttribute('href') === href) return;
  old?.remove();
  const link = document.createElement('link');
  link.id = id;
  link.rel = 'stylesheet';
  link.href = href;
  document.head.appendChild(link);
}

function ensureStylesheets() {
  let href = '/plugins/traveler/plugin.css';
  try {
    const here = new URL(import.meta.url);
    const url = new URL('./plugin.css', here);
    url.search = here.search;
    href = url.href;
  } catch (_) { /* default */ }
  stylesheet('maplibre-css', '/vendor/maplibre/maplibre-gl.css');
  stylesheet('traveler-plugin-css', href);
}

export function mountTraveler() {
  if (tileEl) return tileEl;
  ensureStylesheets();
  mounted = true;
  tileEl = document.createElement('section');
  tileEl.className = 'tile traveler-tile';
  tileEl.dataset.plugin = TRAVELER;

  bodyEl = el('div', 'traveler-body');
  panelEl = el('aside', 'traveler-panel');
  panelEl.setAttribute('aria-label', m('title', null, 'Traveler'));
  headEl = el('div', 'traveler-head');
  headEl.dataset.paneBar = '';
  backBtn = toolButton('ui/arrow-left', m('action.back', null, 'Back'), () => closePage());
  backBtn.classList.add('traveler-back');
  headTitleEl = el('div', 'traveler-head-title');
  headEl.append(backBtn, headTitleEl);
  scrollEl = el('div', 'traveler-scroll');
  panelEl.append(headEl, scrollEl);

  stageEl = el('div', 'traveler-stage');
  mapEl = el('div', 'traveler-map');
  bannerEl = el('div', 'traveler-banner');
  bannerEl.hidden = true;
  bannerEl.setAttribute('role', 'status');
  infoEl = el('div', 'traveler-info');
  infoEl.hidden = true;
  controlsEl = el('div', 'traveler-controls');
  const zoomIn = iconButton({ icon: 'ui/plus', label: m('map.zoomIn', null, 'Zoom in'), onClick: () => view?.zoomBy(1) });
  const zoomOut = iconButton({ icon: 'ui/minus', label: m('map.zoomOut', null, 'Zoom out'), onClick: () => view?.zoomBy(-1) });
  compassBtn = iconButton({ icon: 'ui/compass', label: m('map.north', null, 'Point north'), onClick: () => view?.resetNorth() });
  compassBtn.hidden = true;
  recenterBtn = iconButton({ icon: 'ui/location-arrow', label: m('nav.recenter', null, 'Re-centre'), onClick: () => setFollow(true) });
  recenterBtn.classList.add('traveler-recenter');
  recenterBtn.hidden = true;
  locateBtn = iconButton({ icon: 'ui/locate', label: m('action.locate', null, 'Show my position'), onClick: () => void locate() });
  controlsEl.append(compassBtn, locateBtn, zoomIn, zoomOut, recenterBtn);
  peekEl = el('div', 'traveler-peek');
  peekEl.hidden = true;
  stageEl.append(mapEl, bannerEl, controlsEl, infoEl, peekEl);

  bodyEl.append(panelEl, stageEl);
  tileEl.append(buildBar(), bodyEl);
  applySection(ui.section);

  panes = paneStack(bodyEl, {
    panes: [{ id: 'map', el: stageEl }, { id: 'panel', el: panelEl }],
  });
  bodyEl.addEventListener('pane:change', () => { renderPeek(); requestAnimationFrame(() => view?.resize()); });
  resizer = resizeHandle({
    root: bodyEl, pane: panelEl, prop: '--traveler-panel', min: 280,
    max: (w) => Math.max(300, Math.min(560, w - 320)), key: 'traveler.panel',
    label: m('panel.resize', null, 'Resize the panel'),
    onResize: () => view?.resize(),
  });
  resizeObs = new ResizeObserver(() => view?.resize());
  resizeObs.observe(stageEl);

  lastFix = getCurrentPosition();
  startGpsTracking();
  renderPanel();
  if (ui.section === 'trips') void loadTrips();
  void refreshActiveTrip();
  requestAnimationFrame(() => {
    void ensureMap().then(async () => {
      const hand = pendingHandOff();
      if (hand && takeHandOff(hand)) return;
      // Guidance survives a reload of the page: pick it up again.
      try {
        const guide = await get('/api/navigate/guide');
        if (guide?.route && mounted) enterNavigation(guide);
      } catch (_) { /* none */ }
    });
  });
  return tileEl;
}

export function unmountTraveler() {
  mounted = false;
  if (nav.active) void endNavigation({ silent: true });
  // A trip being recorded keeps the position running without the window.
  void refreshActiveTrip().then((trip) => { if (!trip && !tileEl) stopGpsTracking(); });
  const c = view?.center?.();
  if (c) save(STORE.view, { center: [c.lon, c.lat], zoom: view.zoom() });
  searchAc?.destroy?.();
  resizer?.destroy?.();
  resizeObs?.disconnect();
  panes?.destroy?.();
  sectionSwitch?.destroy?.();
  view?.destroy?.();
  stopVoice();
  tileEl?.remove();
  view = viewPending = null;
  tileEl = barEl = bodyEl = panelEl = headEl = headTitleEl = backBtn = scrollEl = null;
  stageEl = mapEl = peekEl = bannerEl = infoEl = controlsEl = compassBtn = recenterBtn = null;
  sectionSwitch = search = searchAc = locateBtn = styleBtn = settingsBtn = null;
  voiceBtn = overviewBtn = endBtn = panes = resizer = resizeObs = null;
}

export function getTravelerElement() {
  return tileEl;
}

let wired = false;
export function wireTravelerEvents() {
  if (wired) return;
  wired = true;
  window.addEventListener('gps:update', onGpsUpdate);
  window.addEventListener('gps:state', onGpsState);
  window.addEventListener('theme:change', onTheme);
  window.addEventListener('appearance:change', onTheme);
  window.addEventListener('traveler:preview', onPreview);
  window.addEventListener('traveler:trip-changed', onTripChanged);
  window.addEventListener('traveler:session-reset', onSessionReset);
  window.addEventListener('plugin:focus', onFocus);
}

/** Entries core adds to the window's right-click menu. */
export function travelerContextMenu(ctx = {}) {
  const items = [];
  const onMap = !!ctx.target?.closest?.('.traveler-map');
  const p = onMap && Date.now() - lastContextAt < 1500 ? lastContext : null;
  if (p && !nav.active) {
    items.push(
      { type: 'item', label: m('menu.directionsTo', null, 'Directions to here'), icon: 'ui/route', onClick: () => void setDirectionsEnd('to', p) },
      { type: 'item', label: m('menu.directionsFrom', null, 'Directions from here'), icon: 'ui/location-arrow', onClick: () => void setDirectionsEnd('from', p) },
      { type: 'item', label: m('menu.whatsHere', null, "What's here?"), icon: 'ui/info', onClick: () => void showPlaceAt(p) },
      { type: 'item', label: m('menu.setHere', null, 'I am here'), icon: 'ui/pin', onClick: async () => {
        const place = await reverse(p);
        setManualPosition({ lat: p.lat, lon: p.lon, name: place.name });
      } },
      { type: 'separator' },
    );
  }
  items.push({ type: 'item', label: m('menu.centre', null, 'Centre on my position'), icon: 'ui/locate', onClick: () => void locate() });
  if (nav.active) {
    items.push({ type: 'item', label: m('nav.end', null, 'End'), icon: 'ui/close', onClick: () => void endNavigation() });
  } else {
    const pref = load(STORE.style, 'auto');
    items.push({
      type: 'submenu', label: m('action.mapStyle', null, 'Map style'), icon: 'ui/layers',
      items: styleEntries(pref, (v) => () => { save(STORE.style, v); view?.setStyle(mapStyle()); view?.setColors(mapColors()); }),
    });
  }
  return items;
}

export default {
  name: TRAVELER,
  icon: 'apps/traveler',
  mount: mountTraveler,
  unmount: unmountTraveler,
  getElement: getTravelerElement,
  wireEvents: wireTravelerEvents,
  contextMenu: travelerContextMenu,
};
