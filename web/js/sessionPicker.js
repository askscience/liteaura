/**
 * The login screen's desktop picker: an icon in the top right corner that
 * opens a menu of the desktops installed on the machine (LiteAura, GNOME,
 * Plasma, Xfce…). The list comes from `GET /api/auth/sessions` (the server
 * reads the system's session files); the choice is sent with the login as a
 * session id and `shiny-auth` checks it as root. The picker only appears when
 * there is more than LiteAura to choose, and never for a child's account,
 * which always signs into LiteAura.
 *
 * The last desktop of each account is remembered in the login screen's own
 * storage, so the picker shows it again when that account is picked.
 */
import { iconButton } from '../ui/components/button.js';
import { menuSurface, menuItem } from '../ui/components/menu.js';
import { placeMenu } from '../ui/popover.js';
import { apiFetch } from './api.js';
import { t, getLocale } from './i18n.js';

const STORE = 'liteaura.greeter.sessions';
const DEFAULT = 'liteaura';

function readStore() {
  try { return JSON.parse(localStorage.getItem(STORE) || '{}') || {}; } catch { return {}; }
}

function writeStore(map) {
  try { localStorage.setItem(STORE, JSON.stringify(map)); } catch { /* private storage: forget it */ }
}

/** The session's name in the interface language, from the file's `Name[xx]`. */
function localName(session) {
  const names = session.names || {};
  const locale = (getLocale() || '').replace('-', '_');
  return names[locale] || names[locale.split('_')[0]] || session.name;
}

/**
 * Mount the picker on the login overlay. Resolves to null when there is
 * nothing to choose; otherwise `{ setUser(user), choice(), remember(name), destroy() }`.
 */
export async function sessionPicker(host) {
  let sessions = [];
  try {
    const res = await apiFetch('/api/auth/sessions', { authRedirect: false });
    sessions = Array.isArray(res?.sessions) ? res.sessions : [];
  } catch { sessions = []; }
  if (sessions.length < 2) return null;

  const known = new Set(sessions.map((s) => s.id));
  let current = readStore()['*'];
  if (!known.has(current)) current = DEFAULT;
  let user = null;
  let open = false;

  const label = () => {
    const s = sessions.find((x) => x.id === current) || sessions[0];
    return `${t('login.session', null, 'Desktop')}: ${localName(s)}`;
  };
  const btn = iconButton({ icon: 'ui/monitor', label: label(), className: 'gate-session', onClick: () => toggle() });
  btn.setAttribute('aria-haspopup', 'menu');
  btn.setAttribute('aria-expanded', 'false');
  btn.setAttribute('data-gate-in', '');
  const menu = menuSurface({ className: 'gate-session-menu', onEscape: () => close() });

  function sync() {
    const text = label();
    btn.title = text;
    btn.setAttribute('aria-label', text);
    btn.hidden = !!user?.child;
  }

  function render() {
    menu.replaceChildren(...sessions.map((s) => {
      const item = menuItem({ className: 'gate-session-item', label: localName(s), onClick: () => pick(s.id) });
      item.setAttribute('role', 'menuitemradio');
      item.setAttribute('aria-checked', String(s.id === current));
      item.classList.toggle('is-active', s.id === current);
      return item;
    }));
  }

  function onOutside(e) {
    if (!menu.contains(e.target) && !btn.contains(e.target)) close();
  }

  function close() {
    if (!open) return;
    open = false;
    menu.classList.add('hidden');
    btn.setAttribute('aria-expanded', 'false');
    document.removeEventListener('pointerdown', onOutside, true);
  }

  function toggle() {
    if (open) { close(); return; }
    open = true;
    render();
    menu.classList.remove('hidden');
    placeMenu(menu, btn, { align: 'right', minHeight: 120 });
    btn.setAttribute('aria-expanded', 'true');
    document.addEventListener('pointerdown', onOutside, true);
    menu.focusFirst();
  }

  function pick(id) {
    current = id;
    sync();
    close();
  }

  host.append(btn);
  document.body.append(menu);
  sync();

  return {
    /** The account on screen (or null on the profile list). */
    setUser(next) {
      user = next || null;
      const saved = user ? readStore()[user.username] : null;
      if (saved && known.has(saved)) current = saved;
      close();
      sync();
    },
    /** The session id to send with the login, or null for LiteAura. */
    choice() {
      return !user?.child && current !== DEFAULT ? current : null;
    },
    /** The login went through: remember this desktop for the account. */
    remember(name) {
      const map = readStore();
      map['*'] = current;
      if (name) map[name] = current;
      writeStore(map);
    },
    destroy() {
      close();
      btn.remove();
      menu.remove();
    },
  };
}
