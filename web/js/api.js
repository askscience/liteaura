import { getLocale, t } from './i18n.js';

const API_BASE = '';
const SESSION_COOKIE = 'shiny_token';

/**
 * A remote screen's session (Tailscale, the LAN) is kept for this tab only
 * (`sessionStorage`): closing the tab, or opening the link anew, asks for the
 * password again. The machine's own kiosk keeps its token in `localStorage`.
 */
const NO_STORE = { getItem: () => null, setItem() {}, removeItem() {} };
const tabStore = () => (typeof sessionStorage === 'undefined' ? NO_STORE : sessionStorage);

export function getToken() {
  return tabStore().getItem('token') || localStorage.getItem('token');
}

/**
 * Whether this tab is a remote screen (Tailscale, the LAN, a public link)
 * rather than the machine's own session: its token lives in the tab only.
 */
export function isRemoteSession() {
  return !!tabStore().getItem('token');
}

export function setAuth(token, traveler, { remote = false } = {}) {
  if (remote) {
    tabStore().setItem('token', token);
    localStorage.removeItem('token');
  } else {
    localStorage.setItem('token', token);
    tabStore().removeItem('token');
  }
  if (traveler) {
    localStorage.setItem('traveler', JSON.stringify(traveler));
  }
}

export function clearAuth() {
  localStorage.removeItem('token');
  tabStore().removeItem('token');
  localStorage.removeItem('traveler');
  // Best-effort clear of a legacy non-HttpOnly cookie. The current cookie is
  // HttpOnly, so JS can't remove it — server logout (logoutSession) is what
  // actually clears it via `Set-Cookie`.
  document.cookie = `${SESSION_COOKIE}=; Path=/; Max-Age=0; SameSite=Lax`;
}

/**
 * Server-side logout: invalidates the stored session token and clears the
 * HttpOnly `shiny_token` cookie (JavaScript cannot clear an HttpOnly cookie
 * directly). Then wipes the client-side copy. Safe to call even when the
 * token is already invalid.
 */
export async function logoutSession() {
  try {
    await apiFetch('/api/auth/logout', { method: 'POST', authRedirect: false });
  } catch (_) {
    /* already-invalid token — clearing locally is still correct */
  }
  clearAuth();
}

export function getTraveler() {
  try {
    return JSON.parse(localStorage.getItem('traveler') || 'null');
  } catch {
    return null;
  }
}

export class ApiError extends Error {
  /** `code`: the server's machine-readable reason, when it sends one
   *  (e.g. `denied`, `last_admin` from the Users routes). */
  constructor(message, status, code = null) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
  }
}

let sessionCheck = null;

/** Coalesce simultaneous 401s; only a confirmed cookie rejection expires auth. */
async function handleUnauthorized() {
  if (sessionCheck) return sessionCheck;
  const token = getToken();
  const traveler = localStorage.getItem('traveler');
  sessionCheck = (async () => {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 5000);
    try {
      const res = await fetch('/api/travelers/me', { headers: {}, signal: controller.signal });
      // A different login completed while this request was in flight.
      if (getToken() !== token || localStorage.getItem('traveler') !== traveler) return false;
      if (res.ok) {
        const data = await res.json();
        if (!data?.data || getToken() !== token || localStorage.getItem('traveler') !== traveler) return false;
        localStorage.removeItem('token'); // discard the stale bearer; use the valid cookie
        localStorage.setItem('traveler', JSON.stringify(data.data));
        return true;
      }
      if (res.status === 401) {
        clearAuth();
        // Only a session that existed can expire. Once signed out, the app's
        // timers (session refresh, HUD chips) keep getting 401s; announcing
        // each one re-rendered the sign-in screen and wiped what was typed.
        if (token !== null || traveler !== null) {
          window.dispatchEvent(new CustomEvent('auth:expired'));
        }
      }
    } catch (_) {
      // Connectivity and malformed responses cannot prove session expiry.
    } finally {
      clearTimeout(timer);
    }
    return false;
  })();
  try { return await sessionCheck; }
  finally { sessionCheck = null; }
}

/** Shared authentication/recovery for JSON, binary and streaming requests.
 * A rejected request is retried once only after cookie authentication succeeds.
 * Network failures are never retried automatically (a mutation may have run).
 */
export async function apiRequest(path, options = {}) {
  const { authRedirect = true, responseType, ...requestOptions } = options;
  const headers = new Headers(requestOptions.headers);
  const token = getToken();
  if (token && !headers.has('Authorization')) headers.set('Authorization', `Bearer ${token}`);
  headers.set('Accept-Language', getLocale());
  if (typeof options.body === 'string' && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }
  let res;
  try {
    res = await fetch(`${API_BASE}${path}`, { ...requestOptions, headers });
  } catch (err) {
    // The server is away (an update swapping it, a crash): liveUpdate.js
    // listens, says so once and polls until it answers again.
    if (typeof CustomEvent === 'function') window.dispatchEvent?.(new CustomEvent('server:unreachable'));
    throw err;
  }
  if (res.status === 401 && authRedirect && await handleUnauthorized()) {
    // Release the first response body before issuing a replacement request.
    await res.body?.cancel();
    headers.delete('Authorization');
    res = await fetch(`${API_BASE}${path}`, { ...requestOptions, headers });
  }
  // The server holds this screen locked (a reload, another tab): the lock
  // screen comes back (lockScreen.js) and the request fails quietly.
  if (res.status === 423 && typeof CustomEvent === 'function') {
    window.dispatchEvent?.(new CustomEvent('lock:server'));
  }
  return res;
}

export async function apiFetch(path, options = {}) {
  const res = await apiRequest(path, options);

  if (options.responseType === 'blob') {
    if (res.status === 401) {
      throw new ApiError('Session expired. Please sign in again', 401);
    }
    if (!res.ok) {
      const err = await res.text();
      throw new ApiError(err || res.statusText, res.status);
    }
    return res.blob();
  }

  const text = await res.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = null;
  }

  if (res.status === 401) {
    throw new ApiError(data?.error || 'Unauthorized', 401);
  }
  if (!res.ok) {
    throw new ApiError(data?.error || text || res.statusText, res.status, data?.code || null);
  }
  if (text && data === null && text.trim() !== 'null') {
    throw new ApiError(t('api.invalidResponse', null, 'The server returned an invalid response. Try again.'), 502);
  }
  return data;
}

export async function validateSession() {
  // Don't short-circuit on a missing localStorage token: the `shiny_token`
  // session cookie (sent automatically by the browser) may still be valid.
  try {
    const res = await apiFetch('/api/travelers/me', { authRedirect: false });
    if (res?.data) {
      localStorage.setItem('traveler', JSON.stringify(res.data));
    }
    return true;
  } catch (e) {
    // Report the 401 but DON'T wipe the session here — a transient failure
    // must not log the user out. The caller (requireAuth) decides whether to
    // clear auth and show the login screen.
    if (e.status === 401) return false;
    // Transient / server errors must not log the user out.
    return true;
  }
}

/** Voice/assistant language is scoped per traveler, so every user keeps their own. */
function voiceLangKey() {
  const id = getTraveler()?.id;
  return id ? `voice.lang.${id}` : 'voice.lang';
}

/** Explicit per-user language choice, or `null` when following the interface. */
export function getVoiceLangExplicit() {
  return localStorage.getItem(voiceLangKey()) || null;
}

/**
 * Resolved language for speech recognition, spoken replies and the language the
 * assistant writes in: the explicit per-user choice, else the interface
 * language. The interface language follows the system language until the user
 * picks one (Settings → Appearance → Interface language), so this is the system
 * language out of the box — and choosing an interface language switches the
 * voice with it, until a separate voice language is picked under Voice.
 */
export function getVoiceLang() {
  return getVoiceLangExplicit() || getLocale().split('-')[0];
}

/** Persist an explicit language. Pass empty/null to clear it (back to auto). */
export function setVoiceLang(lang) {
  if (lang) localStorage.setItem(voiceLangKey(), lang);
  else localStorage.removeItem(voiceLangKey());
}

/** Follow the interface language again (drop the explicit override). */
export function clearVoiceLang() {
  localStorage.removeItem(voiceLangKey());
}

/**
 * After the interface language changed: move speech recognition and spoken
 * replies to it when the voice stack has that language — even over a voice
 * language picked earlier under Voice, since a new system language is the
 * stronger signal. When it has not, the voice stays on the language it was
 * using (pinned, so it does not drift onto one it cannot speak). `previous` is
 * the voice language from before the change. Dispatches `voice:lang` when the
 * resolved language moved, so the recogniser re-initialises.
 */
export async function syncVoiceLangWithLocale(previous) {
  let codes;
  try {
    const res = await apiFetch('/api/voice/languages');
    codes = (res?.data || []).map((entry) => entry?.code).filter(Boolean);
  } catch (_) {
    return;
  }
  const target = getLocale().split('-')[0];
  if (codes.includes(target)) clearVoiceLang();
  else if (!getVoiceLangExplicit() && previous && codes.includes(previous)) setVoiceLang(previous);
  const lang = getVoiceLang();
  if (lang !== previous) window.dispatchEvent(new CustomEvent('voice:lang', { detail: { lang } }));
}
