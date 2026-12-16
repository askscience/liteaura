/**
 * chatModel.js — the chat's own model selector and its context gauge.
 *
 * The selector lists every saved AI setup (Settings › Assistant) with the
 * models its server offers (GET /api/ai/choices), whichever one Settings has
 * made current. The pick is sent with each turn (`ai_profile`, `ai_model`) and
 * the server keeps it on the conversation, so reopening a chat restores it.
 * "Settings" (empty choice) follows the setup chosen in Settings.
 *
 * The gauge is a small ring by the send button: it fills with the tokens the
 * last request used, against the scale the server gives (`context.scale`),
 * turns orange once the chat reaches the point where it gets summarized and
 * red close to the end. No tooltip: the ring alone. All numbers come from
 * the server.
 */

import { menuSurface, menuItem, setIcon } from '../ui/index.js';
import { apiFetch, getTraveler } from './api.js';
import { t } from './i18n.js';

const CHOICE_KEY = 'chat.aiChoice';
const RED_AT = 0.85;

let btn = null;
let label = null;
let ring = null;
let menu = null;
let open = false;
let profiles = [];
let choice = { profile: '', model: '' };

function choiceKey() {
  const id = getTraveler()?.id;
  return id ? `${CHOICE_KEY}.${id}` : CHOICE_KEY;
}

function loadChoice() {
  try {
    const raw = JSON.parse(localStorage.getItem(choiceKey()) || 'null');
    if (raw && typeof raw.profile === 'string') return { profile: raw.profile, model: raw.model || '' };
  } catch (_) { /* reset below */ }
  return { profile: '', model: '' };
}

function saveChoice() {
  if (choice.profile) localStorage.setItem(choiceKey(), JSON.stringify(choice));
  else localStorage.removeItem(choiceKey());
}

/** What the next turn asks for: `{ai_profile, ai_model}` or nothing. */
export function chatModelChoice() {
  if (!choice.profile) return {};
  return { ai_profile: choice.profile, ai_model: choice.model };
}

function shortModel(model) {
  const m = String(model || '');
  return m.length > 22 ? `${m.slice(0, 21)}…` : m;
}

/** The setup and model the next turn uses: the chat's own choice, else the
 *  setup that is active in Settings. */
function current() {
  const p = profiles.find(x => x.id === choice.profile) || profiles.find(x => x.active);
  if (!p) return null;
  const model = (p.id === choice.profile && choice.model) || p.model;
  return { p, model };
}

function syncButton() {
  if (!btn) return;
  const cur = current();
  // Nothing known yet (or no setup at all): no empty control.
  btn.hidden = !cur;
  if (!cur) return;
  label.textContent = shortModel(cur.model);
  const full = `${cur.p.name} · ${cur.model}`;
  btn.title = t('chat.modelPick', { model: full }, `Model: ${full}`);
  btn.setAttribute('aria-label', btn.title);
}

async function refreshChoices() {
  try {
    const res = await apiFetch('/api/ai/choices', { authRedirect: false });
    profiles = res?.data?.profiles || [];
  } catch (_) {
    profiles = [];
  }
  if (choice.profile && !profiles.some(p => p.id === choice.profile)) {
    choice = { profile: '', model: '' };
    saveChoice();
  }
  syncButton();
}

function close() {
  if (!open) return;
  open = false;
  menu.classList.add('hidden');
  btn.setAttribute('aria-expanded', 'false');
  document.removeEventListener('pointerdown', onOutside, true);
}

function onOutside(e) {
  if (!menu.contains(e.target) && !btn.contains(e.target)) close();
}

function pick(profile, model) {
  choice = { profile, model };
  saveChoice();
  syncButton();
  close();
}

function heading(text) {
  const el = document.createElement('div');
  el.className = 'chat-model-group';
  el.textContent = text;
  return el;
}

function render() {
  menu.replaceChildren();
  const cur = current();
  for (const p of profiles) {
    const where = p.local
      ? t('chat.modelLocal', null, 'on this computer')
      : (p.host || p.provider);
    menu.appendChild(heading(`${p.name} · ${where}`));
    for (const m of p.models) {
      const item = menuItem({ className: 'chat-model-item', label: m, onClick: () => pick(p.id, m) });
      if (cur && cur.p.id === p.id && cur.model === m) item.classList.add('is-active');
      menu.appendChild(item);
    }
  }
}

function place() {
  const r = btn.getBoundingClientRect();
  const w = menu.offsetWidth;
  const h = menu.offsetHeight;
  const left = Math.min(Math.max(8, r.left), window.innerWidth - w - 8);
  const below = r.bottom + 6;
  const top = below + h <= window.innerHeight - 8 ? below : Math.max(8, r.top - h - 6);
  menu.style.left = `${left}px`;
  menu.style.top = `${top}px`;
}

async function toggle() {
  if (open) { close(); return; }
  open = true;
  btn.setAttribute('aria-expanded', 'true');
  render();
  menu.classList.remove('hidden');
  place();
  document.addEventListener('pointerdown', onOutside, true);
  menu.focusFirst();
  // Fetch afresh: a server started since then lists all its models.
  await refreshChoices();
  if (open) { render(); place(); menu.focusFirst(); }
}

/* ── the gauge ───────────────────────────────────────────── */

const CIRC = 2 * Math.PI * 7;


/** Show what a request used: `{used, limit, scale, summary_at}` or null. */
export function setContextUse(ctx) {
  if (!ring) return;
  const arc = ring.querySelector('.chat-context-arc');
  if (!ctx || !ctx.scale) {
    ring.hidden = true;
    return;
  }
  ring.hidden = false;
  const frac = Math.min(1, ctx.used / ctx.scale);
  arc.style.strokeDashoffset = String(CIRC * (1 - frac));
  ring.classList.toggle('is-warn', ctx.used >= ctx.summary_at && frac < RED_AT);
  ring.classList.toggle('is-full', frac >= RED_AT);
  ring.setAttribute('aria-label', `${Math.round(frac * 100)}%`);
}

/** Load a chat's saved model and gauge (null id = a new chat). */
export async function syncChatModel(conversationId) {
  if (!conversationId) {
    setContextUse(null);
    return;
  }
  try {
    const res = await apiFetch(`/api/ai/context?conversation_id=${encodeURIComponent(conversationId)}`, { authRedirect: false });
    const d = res?.data;
    if (!d) return;
    if (d.ai_profile) {
      choice = { profile: d.ai_profile, model: d.ai_model || '' };
      saveChoice();
      syncButton();
    }
    setContextUse(d.context?.used ? d.context : null);
  } catch (_) {
    setContextUse(null);
  }
}

export function initChatModel() {
  const composer = document.getElementById('compose-composer');
  if (!composer) return;
  choice = loadChoice();

  btn = document.createElement('button');
  btn.type = 'button';
  btn.id = 'compose-model-btn';
  btn.className = 'compose-model-btn';
  btn.setAttribute('aria-haspopup', 'menu');
  btn.setAttribute('aria-expanded', 'false');
  label = document.createElement('span');
  label.className = 'compose-model-label';
  const chev = document.createElement('span');
  chev.className = 'compose-model-chev';
  chev.setAttribute('aria-hidden', 'true');
  void setIcon(chev, 'ui/chevron-down', { size: 12 });
  btn.append(label, chev);
  btn.addEventListener('click', () => { void toggle(); });
  // Under the field, as a quiet line of text.
  btn.hidden = true;
  composer.after(btn);

  menu = menuSurface({ className: 'chat-model-menu', onEscape: close });
  document.body.appendChild(menu);

  ring = document.createElement('span');
  ring.className = 'chat-context-ring';
  ring.hidden = true;
  ring.setAttribute('role', 'img');
  ring.innerHTML = `<svg viewBox="0 0 18 18" aria-hidden="true">
    <circle class="chat-context-track" cx="9" cy="9" r="7"/>
    <circle class="chat-context-arc" cx="9" cy="9" r="7"
      stroke-dasharray="${CIRC}" stroke-dashoffset="${CIRC}" transform="rotate(-90 9 9)"/>
  </svg>`;
  composer.insertBefore(ring, document.getElementById('compose-send'));

  syncButton();
  void refreshChoices();
  window.addEventListener('shiny:ai-profiles-changed', () => { void refreshChoices(); });
}
