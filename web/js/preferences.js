import { apiFetch, getTraveler } from './api.js';
import { isMobilePortrait, isMobileScreen, MOBILE_QUERY } from './viewport.js';
import { normalizeTouchBarSetting } from './touchbarShared.js';
import { DEFAULT_HUD_CHIPS, normalizeHudChips, hudChipsDataset } from './hudChipsShared.js';
import { DEFAULT_HUD_WIDGETS, normalizeHudWidgets, hudWidgetsDataset } from './hudWidgetsShared.js';
import { effectivePowerMode, normalizePowerMode } from './powerShared.js';
import { normalizeStore as normalizeWidgetStore } from './widgets/widgetGrid.js';
import { voiceForEngine } from './voiceShared.js';
import { BAR_DEFAULT, barSize } from './desktop/workspaceRules.js';
import { getLocalePreference, setLocalePreference, refreshLocaleFromStorage } from './i18n.js';

const AI_NAME_KEY = 'ai.name';
const AI_PROVIDER_KEY = 'ai.provider';
const AI_THINK_KEY = 'ai.think';
/** Local only: the level the brain button turns back on to. */
const AI_THINK_LAST_KEY = 'ai.think_last';
const OLLAMA_MODEL_KEY = 'ai.ollama_model';
const OPENAI_BASE_URL_KEY = 'ai.openai_base_url';
const OPENAI_API_KEY_KEY = 'ai.openai_api_key';
const OPENAI_MODEL_KEY = 'ai.openai_model';
const SUMMARY_PROFILE_KEY = 'ai.summary_profile';
const SUMMARY_MODEL_KEY = 'ai.summary_model';
const PLUGIN_LAYOUT_KEY = 'plugin.layout';
const LINK_PLUGIN_KEY = 'link.plugin';
const DESKTOP_WORKSPACES_KEY = 'desktop.workspaces';
const DESKTOP_ACTIVE_KEY = 'desktop.active';
const DESKTOP_FOCUS_KEY = 'desktop.plugin_focus';
const DESKTOP_LAYOUT_KEY = 'desktop.layout';
const DESKTOP_WINDOWS_KEY = 'desktop.windows';
const DESKTOP_REMEMBER_KEY = 'session.remember';
const DESKTOP_SURFACE_KEY = 'desktop.surface';
const VOICE_TTS_VOICE_KEY = 'voice.tts_voice';        // Supertonic voice
const VOICE_QWEN_VOICE_KEY = 'voice.qwen_voice';      // Qwen3-TTS speaker
const VOICE_TTS_SPEED_KEY = 'voice.tts_speed';
const VOICE_SILENCE_KEY = 'voice.silence_timeout';
const VOICE_WAKE_KEY = 'voice.wake_word';
const VOICE_CONVERSATION_KEY = 'voice.conversation';
const VOICE_CONVERSATION_TIMEOUT_KEY = 'voice.conversation_timeout';
const VOICE_STT_ENGINE_KEY = 'voice.stt_engine';
const VOICE_WHISPER_MODEL_KEY = 'voice.whisper_model';
const VOICE_TTS_ENGINE_KEY = 'voice.tts_engine';
const VOICE_QWEN_MODEL_KEY = 'voice.qwen_model';
const IMAGE_MODEL_KEY = 'image.model';
const IMAGE_QUALITY_KEY = 'image.quality';
const MUSIC_QUALITY_KEY = 'music.quality';
const MUSIC_STEPS_KEY = 'music.steps';
const MUSIC_METHOD_KEY = 'music.method';
const TOUCHBAR_KEY = 'touchbar.enabled';
const TOUCHBAR_DOCK_KEY = 'touchbar.dock';
const AI_ENABLED_KEY = 'ai.enabled';
const UI_LOCALE_KEY = 'ui.locale';
const STORE_AUTO_UPDATE_KEY = 'store.autoUpdate';
const WEARABLE_KEY = 'ui.wearable';
const DEFAULT_AI_NAME = 'Laura';

function scopedKey(base) {
  const id = getTraveler()?.id;
  return id ? `${base}.${id}` : base;
}

/* ── Server persistence ────────────────────────────────────────
 * Preferences are the user's own space in the DATABASE. localStorage is only
 * a synchronous cache; every write is also flushed (debounced) to
 * /api/preferences, which stores rows keyed by (user_id, key).
 * ─────────────────────────────────────────────────────────────── */

let dirty = new Map();
let flushTimer = null;

function persist(base, rawValue) {
  dirty.set(base, rawValue);
  if (flushTimer) clearTimeout(flushTimer);
  flushTimer = setTimeout(flushPreferences, 400);
}

async function flushPreferences() {
  flushTimer = null;
  if (!dirty.size) return;
  const payload = {};
  for (const [k, v] of dirty) payload[k] = v;
  dirty = new Map();
  try {
    await apiFetch('/api/preferences', {
      method: 'PUT',
      authRedirect: false,
      body: JSON.stringify(payload),
    });
  } catch (_) {
    // Transient failure: put the keys back so the next change re-flushes
    // them (they used to be silently dropped).
    for (const [k, v] of Object.entries(payload)) {
      if (!dirty.has(k)) dirty.set(k, v);
    }
  }
}

/** Force an immediate flush (e.g. before navigating away on "Done"). */
export function flushPreferencesNow() {
  if (flushTimer) {
    clearTimeout(flushTimer);
    flushTimer = null;
  }
  return flushPreferences();
}

/** Load this user's saved preferences from the database into the local cache. */
export async function loadUserPreferences() {
  const id = getTraveler()?.id;
  if (!id) return;
  try {
    const res = await apiFetch('/api/preferences', { authRedirect: false });
    const data = res?.data || {};
    for (const [base, value] of Object.entries(data)) {
      localStorage.setItem(`${base}.${id}`, value);
    }
  } catch (_) {
    // Keep the existing local cache when the server is unreachable.
  }
  applyDesktopSurface();
  applyDesktopGap();
  applyImmersive();
  applyHudChips();
  applyHudWidgets();
  applyLauncher();
  // An open Terminal window picks up the style stored on the server.
  announceTerminalStyle();
  // The interface language may have just arrived from the server; re-apply it
  // (i18n.js owns the value, this is only the persistence side of it).
  await refreshLocaleFromStorage();
  // Modules that follow a per-user setting on their own (wearable.js) re-read it.
  window.dispatchEvent(new CustomEvent('preferences:loaded'));
}

export function getAiName() {
  return localStorage.getItem(scopedKey(AI_NAME_KEY)) || DEFAULT_AI_NAME;
}

export function setAiName(name) {
  const trimmed = (name || '').trim();
  const key = scopedKey(AI_NAME_KEY);
  if (trimmed) localStorage.setItem(key, trimmed);
  else localStorage.removeItem(key);
  persist(AI_NAME_KEY, trimmed);
}

export function getOllamaModel() {
  return localStorage.getItem(scopedKey(OLLAMA_MODEL_KEY)) || '';
}

export function setOllamaModel(model) {
  const trimmed = (model || '').trim();
  const key = scopedKey(OLLAMA_MODEL_KEY);
  if (trimmed) localStorage.setItem(key, trimmed);
  else localStorage.removeItem(key);
  persist(OLLAMA_MODEL_KEY, trimmed);
  // The thinking capability is per model — every surface that shows the
  // brain toggle re-resolves it against the new one.
  window.dispatchEvent(new CustomEvent('ai:settings'));
}

/** The reasoning levels Settings offers; 'off' answers without reasoning. */
export const THINK_LEVELS = ['off', 'low', 'medium', 'high'];

/**
 * Reasoning level: 'off', 'low', 'medium' or 'high' (sent as the agent's
 * `think`). Older stored values: 'false' is off, 'true' or nothing is
 * medium. Ollama only takes on or off; an OpenAI-compatible endpoint gets
 * the level as `reasoning_effort`.
 */
export function getThinkLevel() {
  const v = localStorage.getItem(scopedKey(AI_THINK_KEY));
  if (v === 'false') return 'off';
  return THINK_LEVELS.includes(v) ? v : 'medium';
}

export function setThinkLevel(level) {
  const value = THINK_LEVELS.includes(level) ? level : 'medium';
  if (value !== 'off') localStorage.setItem(scopedKey(AI_THINK_LAST_KEY), value);
  localStorage.setItem(scopedKey(AI_THINK_KEY), value);
  persist(AI_THINK_KEY, value);
  window.dispatchEvent(new CustomEvent('ai:settings'));
}

/** Is reasoning on at any level? (The chat's brain button.) */
export function getThink() {
  return getThinkLevel() !== 'off';
}

/** The brain button: off, or back to the last level chosen. */
export function setThink(on) {
  const last = localStorage.getItem(scopedKey(AI_THINK_LAST_KEY));
  setThinkLevel(on ? (THINK_LEVELS.includes(last) && last !== 'off' ? last : 'medium') : 'off');
}

/** Which AI provider answers the assistant: 'ollama' (default) or 'openai'. */
export function getAiProvider() {
  return localStorage.getItem(scopedKey(AI_PROVIDER_KEY)) || 'ollama';
}

export function setAiProvider(provider) {
  const trimmed = (provider || 'ollama').trim();
  const key = scopedKey(AI_PROVIDER_KEY);
  if (trimmed && trimmed !== 'ollama') localStorage.setItem(key, trimmed);
  else localStorage.removeItem(key);
  persist(AI_PROVIDER_KEY, trimmed === 'ollama' ? '' : trimmed);
  // Only Ollama exposes the thinking capability.
  window.dispatchEvent(new CustomEvent('ai:settings'));
}

export function getOpenAiBaseUrl() {
  return localStorage.getItem(scopedKey(OPENAI_BASE_URL_KEY)) || '';
}

export function setOpenAiBaseUrl(url) {
  const trimmed = (url || '').trim();
  const key = scopedKey(OPENAI_BASE_URL_KEY);
  if (trimmed) localStorage.setItem(key, trimmed);
  else localStorage.removeItem(key);
  persist(OPENAI_BASE_URL_KEY, trimmed);
}

export function getOpenAiApiKey() {
  return localStorage.getItem(scopedKey(OPENAI_API_KEY_KEY)) || '';
}

export function setOpenAiApiKey(keyValue) {
  const trimmed = (keyValue || '').trim();
  const key = scopedKey(OPENAI_API_KEY_KEY);
  if (trimmed) localStorage.setItem(key, trimmed);
  else localStorage.removeItem(key);
  persist(OPENAI_API_KEY_KEY, trimmed);
}

export function getOpenAiModel() {
  return localStorage.getItem(scopedKey(OPENAI_MODEL_KEY)) || '';
}

export function setOpenAiModel(model) {
  const trimmed = (model || '').trim();
  const key = scopedKey(OPENAI_MODEL_KEY);
  if (trimmed) localStorage.setItem(key, trimmed);
  else localStorage.removeItem(key);
  persist(OPENAI_MODEL_KEY, trimmed);
}

/** The saved setup and model that summarize long chats ('' = the chat's own). */
export function getSummaryModel() {
  return {
    profile: localStorage.getItem(scopedKey(SUMMARY_PROFILE_KEY)) || '',
    model: localStorage.getItem(scopedKey(SUMMARY_MODEL_KEY)) || '',
  };
}

export function setSummaryModel(profile, model) {
  for (const [base, value] of [[SUMMARY_PROFILE_KEY, profile || ''], [SUMMARY_MODEL_KEY, profile ? (model || '') : '']]) {
    const key = scopedKey(base);
    if (value) localStorage.setItem(key, value);
    else localStorage.removeItem(key);
    persist(base, value);
  }
}

/**
 * "Remember my workspace" — controls only whether the desktop window
 * arrangement (workspaces, layout, fullscreen) is restored at sign-in. When
 * off, a sign-in starts with a clean desktop; plugin activation and chat are
 * the user's own and persist regardless of this switch.
 */
export function getRemember() {
  return localStorage.getItem(scopedKey(DESKTOP_REMEMBER_KEY)) === 'true';
}

export function setRemember(on) {
  const key = scopedKey(DESKTOP_REMEMBER_KEY);
  if (on) localStorage.setItem(key, 'true');
  else localStorage.removeItem(key);
  persist(DESKTOP_REMEMBER_KEY, on ? 'true' : '');
}

/**
 * Per-plugin window mode: 'tile' (right-rail tile) or 'full' (overlay
 * takeover). Stored per traveler, default 'tile'.
 */
export function getPluginLayout(name) {
  return localStorage.getItem(scopedKey(`${PLUGIN_LAYOUT_KEY}.${name}`)) || 'tile';
}

export function setPluginLayout(name, mode) {
  const key = scopedKey(`${PLUGIN_LAYOUT_KEY}.${name}`);
  if (mode === 'full') localStorage.setItem(key, 'full');
  else localStorage.removeItem(key);
  persist(`${PLUGIN_LAYOUT_KEY}.${name}`, mode === 'full' ? 'full' : '');
}

/**
 * Whether the Craft store updates the apps it installed on its own. Default
 * on: an installed app is a static site the store can replace safely, and a
 * stale app is the thing users notice.
 */
export function getStoreAutoUpdate() {
  return localStorage.getItem(scopedKey(STORE_AUTO_UPDATE_KEY)) !== 'false';
}

export function setStoreAutoUpdate(on) {
  const key = scopedKey(STORE_AUTO_UPDATE_KEY);
  if (on) localStorage.removeItem(key); // default true
  else localStorage.setItem(key, 'false');
  persist(STORE_AUTO_UPDATE_KEY, on ? 'true' : 'false');
}

/**
 * Which plugin opens links clicked anywhere in the kiosk: the `browser` plugin
 * (default) or another installed plugin declaring the `open-urls` capability.
 * Resolved at click time, so a change applies with the next link.
 */
export function getLinkPlugin() {
  return localStorage.getItem(scopedKey(LINK_PLUGIN_KEY)) || 'browser';
}

export function setLinkPlugin(name) {
  const trimmed = (name || 'browser').trim() || 'browser';
  const key = scopedKey(LINK_PLUGIN_KEY);
  if (trimmed !== 'browser') localStorage.setItem(key, trimmed);
  else localStorage.removeItem(key);
  persist(LINK_PLUGIN_KEY, trimmed === 'browser' ? '' : trimmed);
}

/* ── Desktop manager (workspaces + tiling layout) ───────────── */

const DEFAULT_DESKTOP_LAYOUT = {
  mode: 'master',        // 'master' (shown as "Tiling") | 'columns' | 'windows'
  master_ratio: 0.414,   // master fraction (0.25–0.85)
  orientation: 'left',   // 'left' | 'right' | 'top' | 'bottom'
  gap: 4,                // px between windows
  stack_weights: {},     // pluginName -> size of its stack track (relative)
  workspace_dots: BAR_DEFAULT, // workspace numbers the dock bar shows at once
};

function readJson(key, fallback) {
  try {
    const raw = localStorage.getItem(key);
    if (raw == null) return fallback;
    return JSON.parse(raw);
  } catch (_) {
    return fallback;
  }
}

/* ── Update reload ──────────────────────────────────────────── */

/**
 * The page reloads itself once when the core web tree changed under it
 * (`liveUpdate.js`). That is the same session going on, not a new sign-in, so
 * the desktop comes back even with "remember" off: the arrangement is stashed
 * in `sessionStorage` right before the reload and read exactly once after it.
 */
const UPDATE_RELOAD_KEY = 'shiny.updateReload';

export function stashDesktopForReload(snapshot) {
  try {
    sessionStorage.setItem(UPDATE_RELOAD_KEY, JSON.stringify(snapshot || {}));
  } catch (_) { /* private mode: the reload starts clean */ }
}

function updateReloadSnapshot() {
  try {
    const raw = sessionStorage.getItem(UPDATE_RELOAD_KEY);
    return raw ? JSON.parse(raw) : null;
  } catch (_) {
    return null;
  }
}

/** True while the page is booting after an update reload. */
export function isUpdateReload() {
  return updateReloadSnapshot() !== null;
}

/** The boot is done: the next load is an ordinary one. */
export function finishUpdateReload() {
  try {
    sessionStorage.removeItem(UPDATE_RELOAD_KEY);
  } catch (_) { /* nothing stashed */ }
}

/** Ordered workspace list: [{ id, windows: [pluginName] }]. */
export function getWorkspaces() {
  if (!getRemember()) {
    // Fresh mode never restores saved windows — except across an update
    // reload, which continues the session the user already had.
    const stashed = updateReloadSnapshot()?.workspaces;
    return Array.isArray(stashed) ? stashed : null;
  }
  const ws = readJson(scopedKey(DESKTOP_WORKSPACES_KEY), null);
  return Array.isArray(ws) ? ws : null;
}

export function setWorkspaces(workspaces) {
  if (!getRemember()) return; // fresh mode: don't persist the desktop
  const raw = JSON.stringify(workspaces);
  localStorage.setItem(scopedKey(DESKTOP_WORKSPACES_KEY), raw);
  persist(DESKTOP_WORKSPACES_KEY, raw);
}

export function getActiveWorkspaceId() {
  if (!getRemember()) {
    const stashed = updateReloadSnapshot();
    return stashed?.workspaces?.[stashed.active]?.id || null;
  }
  return localStorage.getItem(scopedKey(DESKTOP_ACTIVE_KEY)) || null;
}

export function setActiveWorkspaceId(id) {
  if (!getRemember()) return;
  const key = scopedKey(DESKTOP_ACTIVE_KEY);
  if (id) localStorage.setItem(key, id);
  else localStorage.removeItem(key);
  persist(DESKTOP_ACTIVE_KEY, id || '');
}

/**
 * Plugins in focus mode. Deliberately NOT part of a workspace: focus is a
 * working set ("what I am dealing with right now"), not a place on screen, and
 * the AI has to know about it whichever workspace happens to be up. Reading
 * returns [] in fresh mode, like the rest of the desktop state.
 */
export function getPluginFocus() {
  if (!getRemember()) return [];
  const raw = readJson(scopedKey(DESKTOP_FOCUS_KEY), null);
  if (!Array.isArray(raw)) return [];
  return raw.filter((n) => typeof n === 'string' && n);
}

export function setPluginFocus(names) {
  if (!getRemember()) return; // fresh mode: keep the desktop out of storage
  const raw = JSON.stringify([...new Set(names || [])]);
  localStorage.setItem(scopedKey(DESKTOP_FOCUS_KEY), raw);
  persist(DESKTOP_FOCUS_KEY, raw);
}

/** Tiling layout config, merged over defaults. */
export function getDesktopLayout() {
  const stored = readJson(scopedKey(DESKTOP_LAYOUT_KEY), {});
  const out = { ...DEFAULT_DESKTOP_LAYOUT, ...(stored || {}) };
  out.mode = ['master', 'columns', 'windows'].includes(out.mode) ? out.mode : 'master';
  out.master_ratio = clamp(Number(out.master_ratio) || DEFAULT_DESKTOP_LAYOUT.master_ratio, 0.25, 0.85);
  out.orientation = ['left', 'right', 'top', 'bottom'].includes(out.orientation)
    ? out.orientation : DEFAULT_DESKTOP_LAYOUT.orientation;
  out.gap = Math.round(clamp(Number(out.gap) ?? DEFAULT_DESKTOP_LAYOUT.gap, 0, 40));
  const sw = out.stack_weights;
  out.stack_weights = (sw && typeof sw === 'object' && !Array.isArray(sw)) ? { ...sw } : {};
  out.workspace_dots = barSize(out.workspace_dots);
  // A vertical, phone-like screen has no room for a master/stack split or for
  // floating windows, so it always reads as a column — the stored choice is
  // left alone and comes back with the screen.
  if (isMobilePortrait()) out.mode = 'columns';
  return out;
}

export function setDesktopLayout(layout) {
  const raw = JSON.stringify(layout);
  localStorage.setItem(scopedKey(DESKTOP_LAYOUT_KEY), raw);
  persist(DESKTOP_LAYOUT_KEY, raw);
  applyDesktopGap();
}

/**
 * Publish the layout gap to CSS as `--desktop-gap`. The gap is the desktop's
 * one breathing-room value: it separates tiled windows, frames the top bar
 * (its margins plus the space to the workspace switcher) and holds the window
 * edges off the screen. Written onto <html> so a slider drag re-frames
 * everything without a re-render.
 */
export function applyDesktopGap() {
  document.documentElement.style.setProperty('--desktop-gap', `${getDesktopLayout().gap}px`);
}

/**
 * Floating-window geometry (Windows layout mode): pluginName -> { x, y, w, h, z }.
 * Positions are stored in pixels relative to the tile grid and are only used
 * when the desktop layout is 'windows'.
 */
export function getWindowsGeom() {
  const stored = readJson(scopedKey(DESKTOP_WINDOWS_KEY), {});
  return (stored && typeof stored === 'object' && !Array.isArray(stored)) ? stored : {};
}

export function setWindowsGeom(geom) {
  const raw = JSON.stringify(geom || {});
  localStorage.setItem(scopedKey(DESKTOP_WINDOWS_KEY), raw);
  persist(DESKTOP_WINDOWS_KEY, raw);
}

/* ── Granular desktop surface (window chrome) ─────────────────
 * Fine-grained control over how every plugin window looks and feels.
 * Applied as CSS custom properties on <html> so both the desktop shell and
 * the settings page (live preview) share the same source of truth.
 * ───────────────────────────────────────────────────────────── */

const DEFAULT_DESKTOP_SURFACE = {
  window_radius: 17,     // px corner radius (matches --radius-lg default)
  window_opacity: 86,    // % window background opacity
  window_shadow: false,  // flat by default (hairline aesthetic)
  glass_blur: 24,        // px backdrop blur: window transparency + frosted panels
  // The ambient "blurred mirror" behind a window (photo / PDF page / artwork /
  // accent glow — web/ui/components/glow.js + .tile-glow in tiles.css). Global,
  // so plugins keep calling setTileGlow*() and core decides whether it shows.
  window_background: false,
  title_height: 36,      // px window title bar height
  // The motion language every surface moves in (web/ui/motionStyle.js).
  motion: 'kinetic',
};

/** The motion languages Settings → Appearance offers. */
export const MOTION_CHOICES = ['kinetic', 'fluid', 'depth'];

function numOr(value, fallback) {
  const n = Number(value);
  return Number.isFinite(n) ? n : fallback;
}

/** Window-surface settings merged over defaults, each field clamped. */
export function getDesktopSurface() {
  const stored = readJson(scopedKey(DESKTOP_SURFACE_KEY), {});
  const src = (stored && typeof stored === 'object' && !Array.isArray(stored)) ? stored : {};
  return {
    window_radius: Math.round(clamp(numOr(src.window_radius, DEFAULT_DESKTOP_SURFACE.window_radius), 0, 32)),
    window_opacity: Math.round(clamp(numOr(src.window_opacity, DEFAULT_DESKTOP_SURFACE.window_opacity), 60, 100)),
    window_shadow: src.window_shadow === true,
    glass_blur: Math.round(clamp(numOr(src.glass_blur, DEFAULT_DESKTOP_SURFACE.glass_blur), 0, 24)),
    window_background: src.window_background === undefined
      ? DEFAULT_DESKTOP_SURFACE.window_background
      : src.window_background !== false,
    title_height: Math.round(clamp(numOr(src.title_height, DEFAULT_DESKTOP_SURFACE.title_height), 28, 48)),
    motion: MOTION_CHOICES.includes(src.motion) ? src.motion : DEFAULT_DESKTOP_SURFACE.motion,
  };
}

export function setDesktopSurface(patch) {
  const merged = { ...getDesktopSurface(), ...patch };
  const raw = JSON.stringify(merged);
  localStorage.setItem(scopedKey(DESKTOP_SURFACE_KEY), raw);
  persist(DESKTOP_SURFACE_KEY, raw);
  applyDesktopSurface();
  window.dispatchEvent(new CustomEvent('desktop:surface', { detail: merged }));
}

/** Write the surface settings onto :root as CSS custom properties. */
export function applyDesktopSurface() {
  const s = getDesktopSurface();
  const root = document.documentElement;
  root.style.setProperty('--window-radius', `${s.window_radius}px`);
  root.style.setProperty('--window-opacity', `${s.window_opacity}%`);
  // An empty shadow rather than `none`, so a list (the focus glow) can follow it.
  root.style.setProperty('--window-shadow', s.window_shadow ? 'var(--shadow-glass)' : '0 0 #0000');
  // "Glass blur" drives the backdrop blur of everything frosted: the desktop
  // seen through a translucent window, plugin chrome, and the shared
  // panels/sheets/menus. Writing the base token (not just `-panel`) is what
  // makes the slider do something — themes otherwise own `--glass-blur` and
  // the setting only reached `--glass-blur-panel`. A user value overrides the
  // theme's. `--glass-blur-light` (light scrims) and `--popover-blur` (deliber-
  // ately independent, so menus stay frosted even at 0) keep their theme tuning.
  const blur = `${s.glass_blur}px`;
  root.style.setProperty('--glass-blur', blur);
  root.style.setProperty('--glass-blur-panel', blur);
  // A translucent window gets a backdrop blur (tiles.css); an opaque one does
  // not, so the common case costs no compositing pass.
  root.dataset.windowTranslucent = s.window_opacity < 100 ? '1' : '0';
  // Ambient window background. Off => a data attribute on <html> lets CSS hide
  // the `.tile-glow` layer globally (plugins keep painting it; nothing shows).
  root.dataset.windowBackground = s.window_background ? '1' : '0';
  root.style.setProperty('--tile-header-height', `${s.title_height}px`);
  root.dataset.motion = s.motion;
}

/* ── Lock screen ─────────────────────────────────────────────
 * Settings → Account → Lock screen. `enabled` turns the lock screen on (it
 * locks before a suspend and on demand); `idle` is the inactivity, in
 * seconds, after which the desk locks itself — 0 is "never" (the lock screen
 * is still there on demand); `password` asks for the account password to
 * unlock — without it a swipe up, a key or a mouse move is enough.
 * js/lockScreen.js reads these and follows `lock:settings`.
 * ───────────────────────────────────────────────────────────── */

const LOCK_SCREEN_KEY = 'lock.screen';

/** The idle time Settings accepts, in seconds (0 = never). */
export const LOCK_IDLE_MIN = 10;
export const LOCK_IDLE_MAX = 24 * 60 * 60;

const DEFAULT_LOCK_SCREEN = { enabled: true, password: true, idle: 5 * 60 };

function lockIdle(src) {
  // Earlier builds stored whole minutes as `after`.
  const raw = src.idle !== undefined ? Number(src.idle)
    : (src.after !== undefined ? Number(src.after) * 60 : DEFAULT_LOCK_SCREEN.idle);
  if (!Number.isFinite(raw)) return DEFAULT_LOCK_SCREEN.idle;
  if (raw <= 0) return 0;
  return Math.round(clamp(raw, LOCK_IDLE_MIN, LOCK_IDLE_MAX));
}

export function getLockScreen() {
  const stored = readJson(scopedKey(LOCK_SCREEN_KEY), {});
  const src = (stored && typeof stored === 'object' && !Array.isArray(stored)) ? stored : {};
  return {
    enabled: src.enabled === undefined ? DEFAULT_LOCK_SCREEN.enabled : src.enabled !== false,
    password: src.password === undefined ? DEFAULT_LOCK_SCREEN.password : src.password !== false,
    idle: lockIdle(src),
  };
}

export function setLockScreen(patch) {
  const merged = { ...getLockScreen(), ...patch };
  const raw = JSON.stringify(merged);
  localStorage.setItem(scopedKey(LOCK_SCREEN_KEY), raw);
  persist(LOCK_SCREEN_KEY, raw);
  window.dispatchEvent(new CustomEvent('lock:settings', { detail: merged }));
}

/* ── Fullscreen immersion (autohide + bar position) ───────────
 * While a window is fullscreen the desktop chrome steps aside. These
 * preferences decide what steps aside, and from which edge the top bar comes
 * back: the top bar and the voice bar are independent, so the voice bar can
 * stay up while the bar hides (or nothing hides at all).
 * ───────────────────────────────────────────────────────────── */

const IMMERSIVE_KEY = 'desktop.immersive';

/** Where the fullscreen top bar docks and slides in from. `split` cuts it in
 *  two: the clock, the weather and the status chips stay along the top edge,
 *  the plugin tray and the voice bar move to a dock on the bottom edge
 *  (hudDock.js). */
export const BAR_POSITIONS = ['top', 'left', 'right', 'bottom', 'center', 'split'];

/**
 * When the bar steps away (Settings → Appearance → "Hide the top bar"):
 * `never`; `auto` — always, back when the pointer insists at its edge;
 * `intelli` — only while a window covers it (intellihide), each half of a
 * split bar on its own. Both hiding modes give the bar's band to the windows.
 * `autohide_bar` stays the stored flag older code and settings read: it is
 * true for either hiding mode.
 */
export const BAR_HIDES = ['never', 'auto', 'intelli'];

/* A split bar's two halves are set apart: `bar_hide` / `bar_scale` drive the
 * top half (and every other position), `dock_hide` / `dock_scale` the bottom
 * dock. A profile from before the split settings gives the dock the bar's. */

/**
 * The focused window's menu at the start of a split bar's top half
 * (js/hudWindowMenu.js): `off`; `single` — one item, the window's name, that
 * opens everything it can do; `menubar` — a row of menus as on a Mac: the
 * window's name (full screen, close, search), its sections, then each of its
 * actions, the ones with a menu of their own opening it under the row.
 */
export const WINDOW_MENUS = ['off', 'single', 'menubar'];

/** Where the voice bar is rendered while the bar is split: in the bottom dock,
 *  at its start. Never stored — `effectiveOrbPosition()` derives it. */
export const ORB_IN_DOCK = 'dock';

/**
 * How the top bar is built (Settings → Appearance → "Top bar style"):
 * `rail` — one pill along the edge (the classic bar); `isles` — three pills
 * (time, apps, status) spread along the edge; `strip` — a thin edge-to-edge
 * strip set in type; `capsule` — a compact pill that opens on approach.
 * The look lives in css/barStyles.css; every style docks to every position.
 */
export const BAR_STYLES = ['rail', 'isles', 'strip', 'capsule'];

/**
 * Where the voice bar is: `top-left` rides the top bar's row at its start (at
 * the rail's height and rounding) and follows the bar to whichever edge it
 * docks to; the bottom variants dock it to that corner of the bottom edge on
 * its own, where the width and height settings apply.
 */
export const ORB_POSITIONS = ['bottom-center', 'bottom-left', 'bottom-right', 'top-left'];

/** The one position that rides the top bar instead of holding an edge alone. */
export const ORB_ATTACHED = 'top-left';

/** Range of the top bar size, in percent of the theme's own (Settings →
 *  Appearance → Top bar size). The whole bar scales: pill, icons and type. */
export const BAR_SCALE_MIN = 80;
export const BAR_SCALE_MAX = 160;

const DEFAULT_IMMERSIVE = {
  /** A phone shows no window title bar; this puts it back. */
  phone_titles: false,
  autohide_bar: false,
  bar_hide: 'never',
  bar_position: 'bottom',
  bar_style: 'rail',
  /** Size of the top bar in percent of the theme's (and the style's) own. */
  bar_scale: 100,
  /** The split bar's bottom dock: its own hiding mode and size. */
  dock_hide: 'never',
  dock_scale: 100,
  /** The window menu of a split bar (`WINDOW_MENUS`). */
  window_menu: 'single',
  autohide_orb: false,
  orb_position: 'top-left',
  /** Width and height of the bar on its own edge. Riding the top bar it takes
   *  the rail's size instead, so these apply on the free dock only. */
  orb_width: 64,
  orb_height: 24,
  /** Rounding of the assistant's button in a split bar's dock, where it is an
   *  icon-sized square: 0 = square corners, 50 = a circle. */
  orb_radius: 50,
  orb_color: 'accent',
  /** The bar's own look: `bar` — the theme's plate (the top bar's glass
   *  surface, the theme's text for the dots) — a fixed `dark` or `light`
   *  plate whatever the theme, or `accent`, the body filled with the accent
   *  (or the palette, `orb_color`). */
  orb_style: 'aurora',
  /** Border of the bar: none, the accent hairline, or the palette ring. */
  orb_border: 'palette',
  /** The dot grid that fills the bar (voiceDots.js): how it moves… */
  orb_effect: 'glyph',
  /** …and what it follows: the audio, the assistant's tools, or both. */
  orb_react: 'both',
};

const ORB_COLORS = ['accent', 'palette'];
const ORB_STYLES = ['accent', 'bar', 'dark', 'light', 'aurora'];
const ORB_BORDERS = ['none', 'hairline', 'palette'];
/** The voice bar's dot effects (voiceDots.js) and what they react to. */
export const ORB_EFFECTS = ['glyph', 'eq', 'ripple', 'firefly'];
export const ORB_REACTS = ['voice', 'tools', 'both'];

/** Fullscreen chrome behaviour, merged over defaults. */
export function getImmersive() {
  const stored = readJson(scopedKey(IMMERSIVE_KEY), {});
  const src = (stored && typeof stored === 'object' && !Array.isArray(stored)) ? stored : {};
  const width = Number(src.orb_width);
  const height = Number(src.orb_height);
  const radius = Number(src.orb_radius);
  const barScale = Number(src.bar_scale);
  const dockScale = Number(src.dock_scale);
  const d = DEFAULT_IMMERSIVE;
  // A stored mode wins; a profile from before it carries the autohide flag.
  const legacyAutohide = src.autohide_bar === undefined ? d.autohide_bar : src.autohide_bar !== false;
  const barHide = BAR_HIDES.includes(src.bar_hide) ? src.bar_hide : (legacyAutohide ? 'auto' : 'never');
  const scale = Number.isFinite(barScale)
    ? Math.round(clamp(barScale, BAR_SCALE_MIN, BAR_SCALE_MAX))
    : d.bar_scale;
  return {
    phone_titles: src.phone_titles === true,
    autohide_bar: barHide !== 'never',
    bar_hide: barHide,
    bar_position: BAR_POSITIONS.includes(src.bar_position) ? src.bar_position : d.bar_position,
    bar_style: BAR_STYLES.includes(src.bar_style) ? src.bar_style : d.bar_style,
    bar_scale: scale,
    dock_hide: BAR_HIDES.includes(src.dock_hide) ? src.dock_hide : barHide,
    dock_scale: Number.isFinite(dockScale)
      ? Math.round(clamp(dockScale, BAR_SCALE_MIN, BAR_SCALE_MAX))
      : scale,
    window_menu: WINDOW_MENUS.includes(src.window_menu) ? src.window_menu : d.window_menu,
    autohide_orb: src.autohide_orb === undefined ? d.autohide_orb : src.autohide_orb !== false,
    orb_position: ORB_POSITIONS.includes(src.orb_position) ? src.orb_position : d.orb_position,
    orb_width: Number.isFinite(width) ? Math.round(clamp(width, 64, 400)) : d.orb_width,
    orb_height: Number.isFinite(height) ? Math.round(clamp(height, 24, 72)) : d.orb_height,
    orb_radius: Number.isFinite(radius) ? Math.round(clamp(radius, 0, 50)) : d.orb_radius,
    orb_color: ORB_COLORS.includes(src.orb_color) ? src.orb_color : d.orb_color,
    orb_style: ORB_STYLES.includes(src.orb_style) ? src.orb_style : d.orb_style,
    orb_border: ORB_BORDERS.includes(src.orb_border) ? src.orb_border : d.orb_border,
    orb_effect: ORB_EFFECTS.includes(src.orb_effect) ? src.orb_effect : d.orb_effect,
    orb_react: ORB_REACTS.includes(src.orb_react) ? src.orb_react : d.orb_react,
  };
}

/**
 * Where the voice bar is actually rendered, given both choices.
 *
 * One edge cannot hold both bars: with the top bar docked at the bottom, a
 * bottom-docked voice bar would land on top of it, so it rides the bar's row
 * instead — and a row at the bottom carries it down there with the bar. The
 * stored preference is untouched, so moving the top bar back restores the
 * choice.
 */
export function effectiveOrbPosition(immersive = getImmersive()) {
  // A split bar keeps the assistant with the apps, in the dock below.
  if (immersive.bar_position === 'split') return ORB_IN_DOCK;
  if (immersive.bar_position === 'bottom' && immersive.orb_position.startsWith('bottom')) {
    return ORB_ATTACHED;
  }
  return immersive.orb_position;
}

/** Whether the voice bar rides the bar (its row, or the split bar's dock)
 *  rather than holding its own edge. */
export function orbIsAttached(immersive = getImmersive()) {
  const pos = effectiveOrbPosition(immersive);
  return pos === ORB_ATTACHED || pos === ORB_IN_DOCK;
}

/**
 * The chrome settings as the screen actually wears them. A phone gets one
 * layout, like a mobile OS: a status bar flush along the top edge (the rail,
 * flattened by css/mobile.css), the phone's own bar at the bottom edge
 * (phoneShell.js), nothing hiding and nothing scaled — the side rails, the
 * hover-driven capsule and the pointer-revealed autohide have no meaning under
 * a finger. Only the view changes: `getImmersive()` (and every setter that
 * merges over it) keeps the stored desktop choice, which comes back with the
 * screen.
 */
export function effectiveImmersive(immersive = getImmersive()) {
  if (!isMobileScreen()) return immersive;
  return {
    ...immersive,
    bar_position: 'top',
    bar_style: 'rail',
    bar_scale: 100,
    autohide_bar: false,
    bar_hide: 'never',
    dock_hide: 'never',
    dock_scale: 100,
    autohide_orb: false,
    orb_position: 'bottom-center',
  };
}

export function setImmersive(patch) {
  const merged = { ...getImmersive(), ...patch };
  // The mode and the legacy flag always agree, whichever one was set.
  if ('bar_hide' in patch) merged.autohide_bar = merged.bar_hide !== 'never';
  else if ('autohide_bar' in patch) merged.bar_hide = patch.autohide_bar ? 'auto' : 'never';
  const raw = JSON.stringify(merged);
  localStorage.setItem(scopedKey(IMMERSIVE_KEY), raw);
  persist(IMMERSIVE_KEY, raw);
  applyImmersive();
}

/** Publish the immersion settings to CSS and the fullscreen controller. */
export function applyImmersive() {
  const s = effectiveImmersive();
  const root = document.documentElement;
  // The phone layout (css/mobile.css) keys off this one attribute.
  root.dataset.mobile = isMobileScreen() ? '1' : '0';
  root.dataset.barPos = s.bar_position;
  root.dataset.barStyle = s.bar_style;
  // The bar scales as a whole (css/barStyles.css → "Size"); at 100% nothing
  // is transformed at all.
  root.style.setProperty('--hud-bar-scale', String(s.bar_scale / 100));
  if (s.bar_scale === 100) delete root.dataset.barScaled;
  else root.dataset.barScaled = '1';
  // The split bar's bottom dock has a size of its own (css/fullscreen.css).
  root.style.setProperty('--hud-dock-scale', String(s.dock_scale / 100));
  if (s.dock_scale === 100) delete root.dataset.dockScaled;
  else root.dataset.dockScaled = '1';
  root.dataset.orbPos = effectiveOrbPosition(s);
  root.dataset.orbAttached = orbIsAttached(s) ? '1' : '0';
  root.dataset.orbColor = s.orb_color;
  root.dataset.orbBorder = s.orb_border;
  root.dataset.orbStyle = s.orb_style;
  root.dataset.orbEffect = s.orb_effect;
  // The size the bar takes on its own edge, for the bar element (sphere.css).
  root.style.setProperty('--voice-bar-width', `${s.orb_width}px`);
  root.style.setProperty('--voice-bar-height', `${s.orb_height}px`);
  root.style.setProperty('--voice-roundness', String(s.orb_radius / 100));
  root.dataset.autohideBar = s.autohide_bar ? '1' : '0';
  root.dataset.barHide = s.bar_hide;
  // The bottom dock of a split bar hides on its own terms.
  root.dataset.autohideDock = s.dock_hide !== 'never' ? '1' : '0';
  root.dataset.dockHide = s.dock_hide;
  root.dataset.windowMenu = s.window_menu;
  root.dataset.autohideOrb = s.autohide_orb ? '1' : '0';
  // The phone's window title bars, back by choice (css/mobile.css).
  if (s.phone_titles) root.dataset.phoneTitles = '1';
  else delete root.dataset.phoneTitles;
  window.dispatchEvent(new CustomEvent('desktop:immersive', { detail: s }));
}

/* ── Host status chips (top bar: sound, network, Bluetooth, battery) ────
 * Each top-bar chip shows an icon plus, optionally, a device label and a
 * number (volume / signal / battery). These two switches decide which text
 * parts are visible; hiding both leaves an icon-only button. Applied as data
 * attributes on <html> so the stylesheet can hide the spans without the chip
 * modules re-rendering.
 * ───────────────────────────────────────────────────────────── */

const HUD_CHIPS_KEY = 'hud.chips';

/** Which parts of the host status chips are visible, merged over defaults. */
export function getHudChips() {
  return normalizeHudChips(readJson(scopedKey(HUD_CHIPS_KEY), DEFAULT_HUD_CHIPS));
}

export function setHudChips(patch) {
  const merged = normalizeHudChips({ ...getHudChips(), ...patch });
  const raw = JSON.stringify(merged);
  localStorage.setItem(scopedKey(HUD_CHIPS_KEY), raw);
  persist(HUD_CHIPS_KEY, raw);
  applyHudChips();
}

/** Publish the chip visibility to CSS via data attributes on <html>. */
export function applyHudChips() {
  const ds = hudChipsDataset(getHudChips());
  const root = document.documentElement;
  root.dataset.hudName = ds.hudName;
  root.dataset.hudPercent = ds.hudPercent;
}

/* ── Plugins kept in the bar (the tray) ──────────────────────
 * Like a dock: the tray shows the plugins the user keeps there, plus any
 * plugin whose window is open, which leaves again when it closes. The list is
 * per user, in the order the plugins were added. Until the user changes it,
 * a short default set stands in (only the installed ones show).
 * ───────────────────────────────────────────────────────────── */

const HUD_PINNED_KEY = 'hud.pinned';
export const DEFAULT_PINNED_PLUGINS = ['browser', 'files', 'terminal', 'mail', 'calendar', 'music', 'notes', 'word'];

/** The kept plugins, or the default set while the user never chose. */
export function getPinnedPlugins() {
  const raw = localStorage.getItem(scopedKey(HUD_PINNED_KEY));
  if (raw != null) {
    try {
      const list = JSON.parse(raw);
      if (Array.isArray(list)) return list.filter((n) => typeof n === 'string' && n);
    } catch (_) { /* a broken value falls back to the default */ }
  }
  return [...DEFAULT_PINNED_PLUGINS];
}

export function isPluginPinned(name) {
  return getPinnedPlugins().includes(name);
}

/** Keep a plugin in the bar or take it out; the tray follows (`hud:pinned`). */
export function setPluginPinned(name, pinned) {
  if (!name) return;
  const list = getPinnedPlugins().filter((n) => n !== name);
  if (pinned) list.push(name);
  const raw = JSON.stringify(list);
  localStorage.setItem(scopedKey(HUD_PINNED_KEY), raw);
  persist(HUD_PINNED_KEY, raw);
  window.dispatchEvent(new CustomEvent('hud:pinned', { detail: { name, pinned: !!pinned } }));
}

/* ── Clock + weather chip content (top bar) ──────────────────
 * The clock's date and the weather's description are optional text parts:
 * hiding them leaves the time and the icon + degrees. Applied as data
 * attributes on <html> so the stylesheet hides the spans without the chips
 * re-rendering.
 * ───────────────────────────────────────────────────────────── */

const HUD_WIDGETS_KEY = 'hud.widgets';

/** Which text parts of the clock and weather chips are visible. */
export function getHudWidgets() {
  return normalizeHudWidgets(readJson(scopedKey(HUD_WIDGETS_KEY), DEFAULT_HUD_WIDGETS));
}

export function setHudWidgets(patch) {
  const merged = normalizeHudWidgets({ ...getHudWidgets(), ...patch });
  const raw = JSON.stringify(merged);
  localStorage.setItem(scopedKey(HUD_WIDGETS_KEY), raw);
  persist(HUD_WIDGETS_KEY, raw);
  applyHudWidgets();
}

/** Publish the chip text visibility to CSS via data attributes on <html>. */
export function applyHudWidgets() {
  const ds = hudWidgetsDataset(getHudWidgets());
  const root = document.documentElement;
  root.dataset.hudClockDate = ds.hudClockDate;
  root.dataset.hudWeatherText = ds.hudWeatherText;
}

/* ── Clipboard history (per-user, server-backed) ─────────────
 * The central clipboard service (web/js/clipboard.js) owns the rules; this
 * is only its storage. The entries are small ({ text, source, at } rows,
 * capped by clipboardShared.js), so a preference value is enough — no table.
 * ───────────────────────────────────────────────────────────── */

const CLIPBOARD_HISTORY_KEY = 'clipboard.history';

/** The recorded clipboard entries, newest first (malformed value → empty). */
export function getClipboardHistory() {
  return readJson(scopedKey(CLIPBOARD_HISTORY_KEY), []);
}

export function setClipboardHistory(list) {
  const raw = JSON.stringify(Array.isArray(list) ? list : []);
  localStorage.setItem(scopedKey(CLIPBOARD_HISTORY_KEY), raw);
  persist(CLIPBOARD_HISTORY_KEY, raw);
}

/* ── Voice (per-user, server-backed) ───────────────────────── */

/** The preference key that holds `engine`'s voice. */
function ttsVoiceKey(engine) {
  return engine === 'qwen' ? VOICE_QWEN_VOICE_KEY : VOICE_TTS_VOICE_KEY;
}

/**
 * The stored TTS voice for `engine` (default: the engine in force right now),
 * or '' for "engine default".
 *
 * The two engines' voice sets are disjoint, so a value that does not belong to
 * `engine` — a Qwen speaker stored before the voice was kept per engine, or
 * the pick of an engine Power Saver has swapped away from — is ignored here
 * rather than sent to a server that would answer with a 400.
 */
export function getTtsVoice(engine = getEffectiveTtsEngine()) {
  const stored = localStorage.getItem(scopedKey(ttsVoiceKey(engine)));
  // Voices shared one key (`voice.tts_voice`) before the engines were split, so
  // a speaker picked back then still lives there — for a Qwen user that is a
  // Qwen speaker sitting under the Supertonic key, which this engine's lookup
  // would miss and silently answer in the default voice instead. Fall back to
  // that value; `voiceForEngine` validates it against this engine's own list,
  // so a leftover pick can never reach an engine it does not belong to.
  const legacy = engine === 'qwen' ? localStorage.getItem(scopedKey(VOICE_TTS_VOICE_KEY)) : null;
  return voiceForEngine(engine, stored) || voiceForEngine(engine, legacy);
}

export function setTtsVoice(voice, engine = getEffectiveTtsEngine()) {
  const base = ttsVoiceKey(engine);
  const value = voiceForEngine(engine, voice);
  const key = scopedKey(base);
  if (value) localStorage.setItem(key, value);
  else localStorage.removeItem(key);
  persist(base, value);
}

export function getTtsSpeed() {
  const n = Number(localStorage.getItem(scopedKey(VOICE_TTS_SPEED_KEY)));
  return Number.isFinite(n) && n > 0 ? clamp(n, 0.7, 2.0) : 1.0;
}

export function setTtsSpeed(speed) {
  const n = clamp(numOr(speed, 1.0), 0.7, 2.0);
  localStorage.setItem(scopedKey(VOICE_TTS_SPEED_KEY), String(n));
  persist(VOICE_TTS_SPEED_KEY, String(n));
}

/**
 * Which engine speaks the assistant's replies.
 *
 *   'supertonic' — bundled, small, always available (the default).
 *   'qwen'       — Qwen3-TTS via qwentts.cpp: newer and more natural, and the
 *                  only engine with a Vulkan backend (so an AMD/Intel GPU is
 *                  usable). Opt-in because it needs a one-time build and a
 *                  ~600 MB model download.
 */
export function getTtsEngine() {
  return localStorage.getItem(scopedKey(VOICE_TTS_ENGINE_KEY)) === 'qwen' ? 'qwen' : 'supertonic';
}

export function setTtsEngine(engine) {
  const value = engine === 'qwen' ? 'qwen' : 'supertonic';
  const key = scopedKey(VOICE_TTS_ENGINE_KEY);
  if (value === 'supertonic') localStorage.removeItem(key); // default is implicit
  else localStorage.setItem(key, value);
  persist(VOICE_TTS_ENGINE_KEY, value === 'supertonic' ? '' : value);
}

/**
 * Qwen3-TTS model size. `0.6b-customvoice` is the bundled default;
 * `1.7b-customvoice` is a ~1.2 GB opt-in download.
 */
export function getQwenModel() {
  return localStorage.getItem(scopedKey(VOICE_QWEN_MODEL_KEY)) === '1.7b-customvoice'
    ? '1.7b-customvoice'
    : '0.6b-customvoice';
}

export function setQwenModel(model) {
  const value = model === '1.7b-customvoice' ? '1.7b-customvoice' : '0.6b-customvoice';
  const key = scopedKey(VOICE_QWEN_MODEL_KEY);
  if (value === '0.6b-customvoice') localStorage.removeItem(key);
  else localStorage.setItem(key, value);
  persist(VOICE_QWEN_MODEL_KEY, value === '0.6b-customvoice' ? '' : value);
}

/**
 * Which local model family renders the assistant's images:
 * 'z-image' (default) or 'qwen-image-2.1'. The same key is read server-side
 * from `user_preferences`, so the generate_image tool renders with the model
 * chosen here unless the request names one explicitly.
 */
export function getImageModel() {
  const v = localStorage.getItem(scopedKey(IMAGE_MODEL_KEY));
  return ['z-image', 'qwen-image-2.1'].includes(v) ? v : 'z-image';
}

export function setImageModel(model) {
  const value = ['z-image', 'qwen-image-2.1'].includes(model) ? model : 'z-image';
  const key = scopedKey(IMAGE_MODEL_KEY);
  if (value === 'z-image') localStorage.removeItem(key); // default is implicit
  else localStorage.setItem(key, value);
  persist(IMAGE_MODEL_KEY, value);
}

/**
 * Quality tier for the assistant's local image generation:
 * 'fast' (Q3_K, default) | 'balanced' (Q4_K) | 'high' (Q6_K) | 'max' (Q8_0).
 * The same key is read server-side from `user_preferences`, so the
 * generate_image tool renders at the tier chosen here. Both model families
 * share the tier names.
 */
export function getImageQuality() {
  const v = localStorage.getItem(scopedKey(IMAGE_QUALITY_KEY));
  return ['fast', 'balanced', 'high', 'max'].includes(v) ? v : 'fast';
}

export function setImageQuality(quality) {
  const value = ['fast', 'balanced', 'high', 'max'].includes(quality) ? quality : 'fast';
  const key = scopedKey(IMAGE_QUALITY_KEY);
  if (value === 'fast') localStorage.removeItem(key); // default is implicit
  else localStorage.setItem(key, value);
  persist(IMAGE_QUALITY_KEY, value);
}

/**
 * Quality tier for the assistant's local song generation:
 * 'q4' (Q4_K_M-imat, default) | 'q8' (Q8_0). The same key is read
 * server-side from `user_preferences`, so the generate_song tool renders at
 * the tier chosen here unless the request names one explicitly.
 */
export function getSongQuality() {
  const v = localStorage.getItem(scopedKey(MUSIC_QUALITY_KEY));
  return ['q4', 'q8'].includes(v) ? v : 'q4';
}

export function setSongQuality(quality) {
  const value = ['q4', 'q8'].includes(quality) ? quality : 'q4';
  const key = scopedKey(MUSIC_QUALITY_KEY);
  if (value === 'q4') localStorage.removeItem(key); // default is implicit
  else localStorage.setItem(key, value);
  persist(MUSIC_QUALITY_KEY, value);
}

/** Solver steps for local songs (fewer = faster); read server-side too. */
export const SONG_STEPS = [8, 12, 16, 24, 32];
export function getSongSteps() {
  const n = Number(localStorage.getItem(scopedKey(MUSIC_STEPS_KEY)));
  return SONG_STEPS.includes(n) ? n : 16;
}

export function setSongSteps(steps) {
  const n = SONG_STEPS.includes(Number(steps)) ? Number(steps) : 16;
  localStorage.setItem(scopedKey(MUSIC_STEPS_KEY), String(n));
  persist(MUSIC_STEPS_KEY, String(n));
}

/** Solver for local songs: 'midpoint' (default) | 'wasserstein' (faster). */
export function getSongMethod() {
  const v = localStorage.getItem(scopedKey(MUSIC_METHOD_KEY));
  return v === 'wasserstein' ? v : 'midpoint';
}

export function setSongMethod(method) {
  const v = method === 'wasserstein' ? 'wasserstein' : 'midpoint';
  localStorage.setItem(scopedKey(MUSIC_METHOD_KEY), v);
  persist(MUSIC_METHOD_KEY, v);
}

export function getSilenceTimeout() {
  const n = Number(localStorage.getItem(scopedKey(VOICE_SILENCE_KEY)));
  return Number.isFinite(n) && n >= 3000 ? Math.round(clamp(n, 3000, 30000)) : 8000;
}

export function setSilenceTimeout(ms) {
  const n = Math.round(clamp(numOr(ms, 8000), 3000, 30000));
  localStorage.setItem(scopedKey(VOICE_SILENCE_KEY), String(n));
  persist(VOICE_SILENCE_KEY, String(n));
}

export function getWakeWord() {
  return localStorage.getItem(scopedKey(VOICE_WAKE_KEY)) !== 'false';
}

export function setWakeWord(on) {
  const key = scopedKey(VOICE_WAKE_KEY);
  if (on) localStorage.removeItem(key); // default true
  else localStorage.setItem(key, 'false');
  persist(VOICE_WAKE_KEY, on ? 'true' : 'false');
}

/* ── Desktop widgets (per-user, server-backed) ────────────────
 * Where each widget sits: one layout shared by every workspace or one per
 * workspace number, and the phone home's own (widgets/widgetGrid.js owns the
 * shape, widgets/widgetHost.js draws it). */

const DESKTOP_WIDGETS_KEY = 'desktop.widgets';

export function getWidgetStore() {
  return normalizeWidgetStore(readJson(scopedKey(DESKTOP_WIDGETS_KEY), null));
}

export function setWidgetStore(store) {
  const raw = JSON.stringify(normalizeWidgetStore(store));
  localStorage.setItem(scopedKey(DESKTOP_WIDGETS_KEY), raw);
  persist(DESKTOP_WIDGETS_KEY, raw);
  window.dispatchEvent(new CustomEvent('widgets:store'));
}

/* ── Wearable face (per-user, server-backed) ──────────────────
 * The interface for a watch-sized screen, which also runs on a desktop or a
 * phone: a clock over the full-screen dot grid, no windows, the assistant
 * always listening for its wake word (wearable.js). Off by default. */

export function getWearable() {
  return localStorage.getItem(scopedKey(WEARABLE_KEY)) === 'true';
}

export function setWearable(on) {
  const key = scopedKey(WEARABLE_KEY);
  if (on) localStorage.setItem(key, 'true');
  else localStorage.removeItem(key);
  persist(WEARABLE_KEY, on ? 'true' : 'false');
  window.dispatchEvent(new CustomEvent('wearable:change', { detail: { on: !!on } }));
}

/* ── Conversation window (per-user, server-backed) ────────────
 * Once the wake word has been heard, the assistant stays in conversation: it
 * keeps listening after each answer so a follow-up needs no phrase. On by
 * default — that is what "wake it up and talk to it" means — and it ends on a
 * gesture (a double tap = one thing only, a tap = type) or a stop phrase, not on
 * a timer unless the user picks one. */

export function getConversation() {
  return localStorage.getItem(scopedKey(VOICE_CONVERSATION_KEY)) !== 'false';
}

export function setConversation(on) {
  const key = scopedKey(VOICE_CONVERSATION_KEY);
  if (on) localStorage.removeItem(key); // default true
  else localStorage.setItem(key, 'false');
  persist(VOICE_CONVERSATION_KEY, on ? 'true' : 'false');
}

/**
 * How long the conversation stays open after a reply, in milliseconds.
 * `0` — the default — means "until the user stops it".
 */
export function getConversationTimeout() {
  const raw = localStorage.getItem(scopedKey(VOICE_CONVERSATION_TIMEOUT_KEY));
  if (raw === null) return 0;
  const n = Number(raw);
  return Number.isFinite(n) && n >= 0 ? Math.round(clamp(n, 0, 60000)) : 0;
}

export function setConversationTimeout(ms) {
  const n = Math.round(clamp(numOr(ms, 0), 0, 60000));
  localStorage.setItem(scopedKey(VOICE_CONVERSATION_TIMEOUT_KEY), String(n));
  persist(VOICE_CONVERSATION_TIMEOUT_KEY, String(n));
}

/* ── Speech recognition engine (per-user, server-backed) ──── */

/** Which STT engine voice input uses: 'whisper' (default) or 'vosk'. */
export function getSttEngine() {
  return localStorage.getItem(scopedKey(VOICE_STT_ENGINE_KEY)) === 'vosk' ? 'vosk' : 'whisper';
}

export function setSttEngine(engine) {
  const value = engine === 'vosk' ? 'vosk' : 'whisper';
  const key = scopedKey(VOICE_STT_ENGINE_KEY);
  if (value === 'whisper') localStorage.removeItem(key); // default is implicit
  else localStorage.setItem(key, value);
  persist(VOICE_STT_ENGINE_KEY, value === 'whisper' ? '' : value);
}

/**
 * faster-whisper model size. `tiny` is bundled with the app; `small` is a
 * ~480 MB opt-in download.
 */
export function getWhisperModel() {
  return localStorage.getItem(scopedKey(VOICE_WHISPER_MODEL_KEY)) === 'small' ? 'small' : 'tiny';
}

export function setWhisperModel(model) {
  const value = model === 'small' ? 'small' : 'tiny';
  const key = scopedKey(VOICE_WHISPER_MODEL_KEY);
  if (value === 'tiny') localStorage.removeItem(key);
  else localStorage.setItem(key, value);
  persist(VOICE_WHISPER_MODEL_KEY, value === 'tiny' ? '' : value);
}

/* ── Power management (per-user, server-backed) ──────────────
 * A stored mode, an automatic-power-saver switch and a "Low power AI" switch.
 * The *effective* mode also depends on the live battery status, which the
 * battery chip feeds in with `setPowerBatteryStatus()`. Whenever the effective
 * mode changes, `power:changed` fires so voice.js can re-resolve its engines.
 * ─────────────────────────────────────────────────────────────── */

const POWER_MODE_KEY = 'power.mode';
const POWER_AUTO_SAVER_KEY = 'power.auto_saver';
const POWER_LOW_AI_KEY = 'power.low_power_ai';

let powerBatteryStatus = null;
let effectivePowerModeCache = null;

/** The chosen power mode: 'performance', 'balanced' (default) or 'saver'. */
export function getPowerMode() {
  return normalizePowerMode(localStorage.getItem(scopedKey(POWER_MODE_KEY)));
}

export function setPowerMode(mode) {
  const value = normalizePowerMode(mode);
  const key = scopedKey(POWER_MODE_KEY);
  if (value === 'balanced') localStorage.removeItem(key); // default is implicit
  else localStorage.setItem(key, value);
  persist(POWER_MODE_KEY, value === 'balanced' ? '' : value);
  recomputeEffectivePowerMode();
  announcePowerSettings();
}

/** Whether Balanced drops to Power Saver on battery / low charge. Default on. */
export function getAutoPowerSaver() {
  return localStorage.getItem(scopedKey(POWER_AUTO_SAVER_KEY)) !== 'false';
}

export function setAutoPowerSaver(on) {
  const key = scopedKey(POWER_AUTO_SAVER_KEY);
  if (on) localStorage.removeItem(key); // default true
  else localStorage.setItem(key, 'false');
  persist(POWER_AUTO_SAVER_KEY, on ? 'true' : 'false');
  recomputeEffectivePowerMode();
  announcePowerSettings();
}

/**
 * Whether Power Saver switches the AI to lighter engines (Vosk + Supertonic).
 * On by default — the whole point of the saver for a voice-first app.
 */
export function getLowPowerAi() {
  return localStorage.getItem(scopedKey(POWER_LOW_AI_KEY)) !== 'false';
}

export function setLowPowerAi(on) {
  const key = scopedKey(POWER_LOW_AI_KEY);
  if (on) localStorage.removeItem(key); // default true
  else localStorage.setItem(key, 'false');
  persist(POWER_LOW_AI_KEY, on ? 'true' : 'false');
  recomputeEffectivePowerMode();
  announcePowerSettings();
}

/** The mode actually in force, from the stored mode + battery status. */
export function getEffectivePowerMode() {
  if (effectivePowerModeCache == null) recomputeEffectivePowerMode();
  return effectivePowerModeCache || 'balanced';
}

/**
 * Feed the latest battery snapshot in (from the battery chip). Recomputes the
 * effective mode and announces a change on `power:changed`.
 */
export function setPowerBatteryStatus(status) {
  powerBatteryStatus = status || null;
  recomputeEffectivePowerMode();
  announcePowerSettings();
}

/** Tell open power surfaces (menu, Settings) that a stored value changed. */
function announcePowerSettings() {
  if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
    window.dispatchEvent(new Event('power:settings'));
  }
}

/** The last battery snapshot fed in by the battery chip (may be null). */
export function getPowerBatteryStatus() {
  return powerBatteryStatus;
}

function recomputeEffectivePowerMode() {
  const next = effectivePowerMode(getPowerMode(), getAutoPowerSaver(), powerBatteryStatus);
  if (next === effectivePowerModeCache) return;
  effectivePowerModeCache = next;
  if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
    window.dispatchEvent(new CustomEvent('power:changed', { detail: { mode: next } }));
  }
}

/** True when Power Saver is in force and it is allowed to switch engines. */
export function isLowPowerAiActive() {
  return getEffectivePowerMode() === 'saver' && getLowPowerAi();
}

/**
 * The STT engine voice input should use right now. Low-power AI overrides the
 * Voice setting with Vosk without overwriting it — leaving the saver restores
 * the user's own choice.
 */
export function getEffectiveSttEngine() {
  return isLowPowerAiActive() ? 'vosk' : getSttEngine();
}

/** The TTS engine replies should use right now. Low-power AI forces Supertonic. */
export function getEffectiveTtsEngine() {
  return isLowPowerAiActive() ? 'supertonic' : getTtsEngine();
}

/* ── AI on/off: "No slop" (per-user, server-backed) ───────── */

/**
 * Whether this user has any AI at all. Off ("No slop", chosen in the installer
 * or here in Settings) means no chat, no agent, no voice: the voice bar opens
 * the launcher instead. A missing value means on. The server seeds `false` for
 * a new account on a "No slop" install and refuses chat/agent while it is off.
 */
export function isAiEnabled() {
  return localStorage.getItem(scopedKey(AI_ENABLED_KEY)) !== 'false';
}

export function setAiEnabled(on) {
  const key = scopedKey(AI_ENABLED_KEY);
  if (on) localStorage.removeItem(key); // default is implicit
  else localStorage.setItem(key, 'false');
  persist(AI_ENABLED_KEY, on ? '' : 'false');
  // app.js listens so the voice bar switches role without a reload.
  window.dispatchEvent(new CustomEvent('ai:settings', { detail: { enabled: !!on } }));
}

/* ── Touch Bar (per-user, server-backed) ───────────────────── */

/**
 * Whether Touch Bar input is honoured: `auto` (follow the host's detection),
 * `on` (force it, useful to try the buttons on a normal keyboard) or `off`.
 */
export function getTouchBarEnabled() {
  return normalizeTouchBarSetting(localStorage.getItem(scopedKey(TOUCHBAR_KEY)));
}

export function setTouchBarEnabled(mode) {
  const value = normalizeTouchBarSetting(mode);
  const key = scopedKey(TOUCHBAR_KEY);
  if (value === 'auto') localStorage.removeItem(key); // default is implicit
  else localStorage.setItem(key, value);
  persist(TOUCHBAR_KEY, value === 'auto' ? '' : value);
  // The runtime listens for this so a change applies without a reload.
  window.dispatchEvent(new CustomEvent('touchbar:settings'));
}

/**
 * Whether the dock lives on the Touch Bar instead of the screen. Only a
 * machine whose shell draws the bar honours it (`touchbarHost.js`).
 */
export function getTouchBarDock() {
  return localStorage.getItem(scopedKey(TOUCHBAR_DOCK_KEY)) === '1';
}

export function setTouchBarDock(on) {
  const key = scopedKey(TOUCHBAR_DOCK_KEY);
  if (on) localStorage.setItem(key, '1');
  else localStorage.removeItem(key);
  persist(TOUCHBAR_DOCK_KEY, on ? '1' : '');
  window.dispatchEvent(new CustomEvent('touchbar:settings'));
}

/* ── Interface language (per-user, server-backed) ──────────────
 * The value itself lives in i18n.js (it has to be readable before any other
 * module boots, and applied without one); this is only its persistence:
 * `''` means "automatic" (follow the system language).
 * ─────────────────────────────────────────────────────────────── */

/** The chosen interface language, or '' when following the system language. */
export function getUiLocale() {
  return getLocalePreference();
}

export function setUiLocale(code) {
  const value = (code || '').trim();
  const applied = setLocalePreference(value);
  persist(UI_LOCALE_KEY, value);
  return applied;
}

function clamp(n, min, max) {
  return Math.min(max, Math.max(min, n));
}

/* ── Iroh remote access ───────────────────────────────────────── */

const REMOTE_ALLOW_TERMINAL_KEY = 'remote.allow_terminal';

/**
 * Whether a remote (Iroh) client may open the Terminal — a real shell on this
 * machine. Off by default; the server enforces this.
 */
export function getRemoteAllowTerminal() {
  return localStorage.getItem(scopedKey(REMOTE_ALLOW_TERMINAL_KEY)) === 'true';
}

export function setRemoteAllowTerminal(on) {
  const key = scopedKey(REMOTE_ALLOW_TERMINAL_KEY);
  if (on) localStorage.setItem(key, 'true');
  else localStorage.removeItem(key);
  persist(REMOTE_ALLOW_TERMINAL_KEY, on ? 'true' : '');
}

/* ── Terminal look ────────────────────────────────────────────── */

const TERMINAL_STYLE_KEY = 'terminal.style';

/**
 * The Terminal window's style — cursor motion and surface, never colour (the
 * theme's `--terminal-*` tokens and the accent colour every style). The ids
 * match `TERMINAL_STYLES` in plugins/terminal/web/fx.js.
 */
export const TERMINAL_STYLES = ['smear', 'glass', 'paper', 'blocks'];
export const DEFAULT_TERMINAL_STYLE = 'smear';

export function getTerminalStyle() {
  const value = localStorage.getItem(scopedKey(TERMINAL_STYLE_KEY));
  return TERMINAL_STYLES.includes(value) ? value : DEFAULT_TERMINAL_STYLE;
}

export function setTerminalStyle(style) {
  const value = TERMINAL_STYLES.includes(style) ? style : DEFAULT_TERMINAL_STYLE;
  localStorage.setItem(scopedKey(TERMINAL_STYLE_KEY), value);
  persist(TERMINAL_STYLE_KEY, value);
  announceTerminalStyle();
}

function announceTerminalStyle() {
  if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
    window.dispatchEvent(new CustomEvent('terminal:style', { detail: { style: getTerminalStyle() } }));
  }
}

/* ── Plugin launcher (three-finger swipe down) ─────────────────
 * Which launcher the gesture opens and what it shows besides the plugins.
 * The look lives in css/launcher.css, the content in launcher.js; both read
 * `html[data-launcher-style]`, and `launcher:change` re-renders an open one.
 * ───────────────────────────────────────────────────────────── */

const LAUNCHER_KEY = 'desktop.launcher';

/**
 * `grid` — the full-screen icon grid with a search field; `sheet` — a sheet
 * hanging from the top bar, plugins by category beside the recent files;
 * `command` — a keyboard-first palette born from the bar; `mosaic` — a bento
 * of recent files above every plugin.
 */
export const LAUNCHER_STYLES = ['grid', 'sheet', 'command', 'mosaic'];

const DEFAULT_LAUNCHER = {
  style: 'grid',
  /** Recent files (from the Files plugin, when installed). */
  recents: true,
  /** Live previews of the open windows — off by default: the window
   *  overview (swipe up) already shows them. */
  windows: false,
};

export function getLauncher() {
  const stored = readJson(scopedKey(LAUNCHER_KEY), {});
  const src = (stored && typeof stored === 'object' && !Array.isArray(stored)) ? stored : {};
  const d = DEFAULT_LAUNCHER;
  return {
    style: LAUNCHER_STYLES.includes(src.style) ? src.style : d.style,
    recents: src.recents === undefined ? d.recents : src.recents !== false,
    windows: src.windows === undefined ? d.windows : src.windows === true,
  };
}

export function setLauncher(patch) {
  const merged = { ...getLauncher(), ...patch };
  const raw = JSON.stringify(merged);
  localStorage.setItem(scopedKey(LAUNCHER_KEY), raw);
  persist(LAUNCHER_KEY, raw);
  applyLauncher();
}

/**
 * The launcher as the screen shows it: the keyboard-first palette needs a
 * keyboard, so a phone opens the full-screen grid instead (its home screen).
 * The stored choice is kept for the desktop.
 */
export function effectiveLauncher(launcher = getLauncher()) {
  if (!isMobileScreen() || launcher.style !== 'command') return launcher;
  return { ...launcher, style: 'grid' };
}

export function applyLauncher() {
  const s = effectiveLauncher();
  const root = document.documentElement;
  root.dataset.launcherStyle = s.style;
  // Settings → Appearance draws its launcher preview from these.
  root.dataset.launcherRecents = s.recents ? '1' : '0';
  root.dataset.launcherWindows = s.windows ? '1' : '0';
  window.dispatchEvent(new CustomEvent('launcher:change', { detail: s }));
}

/* ── Desktop search (the launcher's search field) ──────────────
 * What the launcher searches besides the plugins: the home's files and what
 * the plugins offer (notes, mail, documents). The server keeps one index per
 * user and enforces this choice before storing anything
 * (src/services/local_search/settings.rs reads the same key): a source that
 * is off is emptied at once. Light by default: file names and titles, no
 * contents, no hidden files; mail starts off (its plugin declares it).
 * ───────────────────────────────────────────────────────────── */

const SEARCH_KEY = 'search.settings';
/** `off` keeps nothing, `titles` names and titles, `contents` the text too. */
export const SEARCH_LEVELS = ['off', 'titles', 'contents'];

const DEFAULT_SEARCH = {
  enabled: true,
  files: 'titles',
  hidden: false,
  exclude: [],
  /** Per plugin; a plugin missing here uses the level it declares. */
  plugins: {},
};

export function getSearchSettings() {
  const stored = readJson(scopedKey(SEARCH_KEY), {});
  const src = (stored && typeof stored === 'object' && !Array.isArray(stored)) ? stored : {};
  const d = DEFAULT_SEARCH;
  const level = (v, fallback) => (v === 'names' ? 'titles' : (SEARCH_LEVELS.includes(v) ? v : fallback));
  const plugins = {};
  if (src.plugins && typeof src.plugins === 'object') {
    for (const [name, v] of Object.entries(src.plugins)) {
      if (SEARCH_LEVELS.includes(v)) plugins[name] = v;
    }
  }
  return {
    enabled: src.enabled === undefined ? d.enabled : src.enabled !== false,
    files: level(src.files, d.files),
    hidden: src.hidden === true,
    exclude: Array.isArray(src.exclude) ? src.exclude.filter((p) => typeof p === 'string' && p.trim()) : [],
    plugins,
  };
}

/** The level one plugin is searched at, given the level it declares. */
export function searchLevelFor(name, declared = 'off', settings = getSearchSettings()) {
  if (!settings.enabled) return 'off';
  return settings.plugins[name] || (SEARCH_LEVELS.includes(declared) ? declared : 'off');
}

export function setSearchSettings(patch) {
  const merged = { ...getSearchSettings(), ...patch };
  const raw = JSON.stringify(merged);
  localStorage.setItem(scopedKey(SEARCH_KEY), raw);
  persist(SEARCH_KEY, raw);
  window.dispatchEvent(new CustomEvent('search:settings', { detail: merged }));
}

// Turning a phone (or resizing a window across the breakpoint) swaps the
// effective chrome and launcher; the stored choices are untouched.
MOBILE_QUERY?.addEventListener?.('change', () => {
  applyImmersive();
  applyLauncher();
});

/* ── Early surface application ─────────────────────────────────
 * `loadUserPreferences()` (which calls applyDesktopSurface()) only runs after
 * auth resolves, but the desktop can have already painted by then. Apply the
 * last session's cached surface and layout gap now so a translucent/blurred
 * window, a disabled ambient background and the desktop's frame are correct
 * from the first frame; the stored server values simply re-apply the same
 * result a moment later.
 * ─────────────────────────────────────────────────────────────── */
if (typeof document !== 'undefined') {
  applyDesktopSurface();
  applyDesktopGap();
  applyHudWidgets();
  applyLauncher();
}

/* ── Keyboard ──────────────────────────────────────────────────
 * The virtual keyboard's choices (the Keyboard plugin draws it): which
 * layouts the language key cycles through, whether the strip suggests words
 * and whether space corrects a misspelt one. `autoDownloaded` remembers the
 * languages whose dictionary was fetched on its own, so one the user deleted
 * is not fetched again behind their back. An empty `layouts` means the
 * default: the interface language, then English.
 * ───────────────────────────────────────────────────────────── */

const KEYBOARD_KEY = 'keyboard.settings';

export function getKeyboardSettings() {
  const stored = readJson(scopedKey(KEYBOARD_KEY), {});
  const src = (stored && typeof stored === 'object' && !Array.isArray(stored)) ? stored : {};
  const codes = (v) => (Array.isArray(v) ? v.filter((c) => typeof c === 'string' && /^[a-z]{2}$/.test(c)) : []);
  return {
    layouts: codes(src.layouts),
    suggestions: src.suggestions !== false,
    autocorrect: src.autocorrect !== false,
    autoDownloaded: codes(src.autoDownloaded),
  };
}

export function setKeyboardSettings(patch) {
  const merged = { ...getKeyboardSettings(), ...patch };
  const raw = JSON.stringify(merged);
  localStorage.setItem(scopedKey(KEYBOARD_KEY), raw);
  persist(KEYBOARD_KEY, raw);
  window.dispatchEvent(new CustomEvent('keyboard:settings', { detail: merged }));
}
