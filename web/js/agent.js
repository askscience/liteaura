import { apiFetch, apiRequest, getVoiceLang, getTraveler, ApiError } from './api.js';
import { chatModelChoice, setContextUse, syncChatModel } from './chatModel.js';
import { renderArtifact } from './artifacts.js';
import {
  adoptArtifact,
  upsertArtifact,
  applyDockDestinationGroup,
  destinationKeyForArtifact,
} from './artifactStore.js';
import { loadContextInsights } from './insights/insightCards.js';
import { speak, stopSpeaking, startBargeInMonitor, stopBargeInMonitor } from './voice.js';
import { setSphereState } from './sphere.js';
import { refreshActiveTrip } from './gps.js';
import { navigateInTraveler, isTravelerNavigating, tripChanged } from './travelerLink.js';
import { getAiName, getOllamaModel, getThinkLevel } from './preferences.js';
import { getDesktopSnapshot } from './desktop.js';
import { pluginIconEl } from './pluginIcon.js';
import { setDockStep, clearDockStep } from './dockStep.js';
import { showImagePlaceholder, clearImagePlaceholder, showSongPlaceholder, clearSongPlaceholder, renderAgentMedia, appendToolCard } from './textInput.js';
import { t, tp } from './i18n.js';

const TRIP_ACTIONS = new Set(['create_trip', 'start_trip', 'end_trip']);

async function syncTripsAfterAgent(res) {
  if (!res?.actions_taken?.some((a) => TRIP_ACTIONS.has(a.action))) return;

  const trip = await refreshActiveTrip();
  tripChanged(trip);
  window.dispatchEvent(new CustomEvent('trips:changed'));

  const tripAction = res.actions_taken.find((a) => TRIP_ACTIONS.has(a.action));
  if (tripAction?.result === 'error') {
    window.dispatchEvent(new CustomEvent('app:toast', {
      detail: { message: t('agent.tripActionFailed', null, 'Trip action failed'), type: 'error' },
    }));
    return;
  }

  if (trip?.name) {
    window.dispatchEvent(new CustomEvent('app:toast', {
      detail: {
        message: t('agent.activeTrip', { name: trip.name }, `Active trip: ${trip.name}`),
        type: 'info',
      },
    }));
  }
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

function pickPrimaryArtifact(artifacts) {
  if (!artifacts?.length) return null;
  return (
    artifacts.find((a) => a.theme === 'overview') ||
    artifacts.find((a) => (a.type || a.artifact_type) === 'travel_plan') ||
    artifacts[0]
  );
}

/**
 * A tool's artifact arrived mid-turn (it is already saved server-side). Adopt
 * it and surface its window now: the assistant's next tool may need to drive
 * that window (the Browser's tab/read/click tools do exactly that).
 */
function handleAgentArtifact(artifact) {
  if (!artifact || typeof artifact !== 'object') return;
  const saved = adoptArtifact(artifact);
  if (isTravelerNavigating()) return;
  renderArtifact(saved);
}

async function ingestAgentArtifacts(artifacts) {
  if (isTravelerNavigating()) return;
  if (!artifacts?.length) return;
  const ids = [];
  for (const art of artifacts) {
    const saved = await upsertArtifact(art);
    ids.push(saved.id);
  }
  const primary = pickPrimaryArtifact(artifacts);
  const destKey = destinationKeyForArtifact(primary);
  if (destKey) {
    applyDockDestinationGroup(destKey, ids);
  }
  if (primary) {
    renderArtifact(primary);
    if (primary.coordinates?.lat != null && primary.coordinates?.lon != null) {
      const dest = primary.destination || primary.title;
      void loadContextInsights(dest, primary.coordinates.lat, primary.coordinates.lon);
    }
  }
  if (artifacts.length > 1) {
    window.dispatchEvent(new CustomEvent('app:toast', {
      detail: {
        message: tp('chat.artifactCount', artifacts.length, null,
          `${artifacts.length} guides ready. Tap an icon below`),
        type: 'info',
      },
    }));
  }
}

async function streamText(text, onStream, delayMs = 14, isCancelled = null) {
  if (!text) {
    onStream('');
    return;
  }
  const parts = text.match(/\S+\s*|\s+/g) || [text];
  let acc = '';
  for (const part of parts) {
    if (isCancelled?.()) return;
    acc += part;
    onStream(acc);
    await sleep(delayMs);
  }
}

/** The assistant's `navigate_to` answered with a route: Traveler drives it. */
async function handleNavigation(res) {
  if (!res?.navigation) return false;
  const started = await navigateInTraveler(res.navigation);
  if (started) {
    window.dispatchEvent(new CustomEvent('app:toast', {
      detail: {
        message: t('agent.navigatingTo', { destination: res.navigation.destination },
          `Navigating to ${res.navigation.destination}`),
        type: 'info',
      },
    }));
  }
  return started;
}

function buildAgentBody(message, mode, context, voice = false, turnId = null, correction = false) {
  // Same per-user resolved language as voice (explicit choice or browser
  // default), so the AI replies in the language the user actually hears.
  const lang = getVoiceLang();
  const body = {
    message, mode, lang, context,
    ai_name: getAiName(),
    desktop: getDesktopSnapshot(),
    stream: true,
    // Voice requests (STT in, TTS out) must come back as conversational prose
    // — the model is told to skip markdown and lists so the answer reads well
    // aloud. Typed requests keep normal formatting.
    voice: !!voice,
  };
  // Lets the core abort this exact turn when the user stops it.
  if (turnId) body.turn_id = turnId;
  // The user stopped the assistant mid-answer and is correcting the request.
  // The core records it as an invisible note next to the turn it interrupted,
  // so "no, intendo Milano" is read against what it corrects.
  if (correction) body.correction = true;
  const model = getOllamaModel();
  if (model) body.ollama_model = model;
  // The brain toggle: ask a thinking model for its reasoning trace (the core
  // downgrades this to the model default when the model cannot think).
  body.think = getThinkLevel();
  const conversation = currentConversationId();
  if (conversation) body.conversation_id = conversation;
  // The chat's own model selector (empty = the setup chosen in Settings).
  Object.assign(body, chatModelChoice());
  return body;
}

/* ── The turn in flight (stop / barge-in) ────────────────────
 * Exactly one agent turn runs at a time. Tracking it here (rather than in each
 * caller) is what lets the stop button, the voice bar and the voice barge-in all mean
 * the same thing: abandon this answer, and let the core record that the user
 * stopped it so the model understands the truncated thread.
 * ─────────────────────────────────────────────────────────── */

let activeTurn = null;

function newTurnId() {
  const uuid = globalThis.crypto?.randomUUID?.();
  return uuid || `turn-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
}

function beginTurn() {
  activeTurn = {
    id: newTurnId(),
    conversationId: currentConversationId(),
    controller: new AbortController(),
    handlers: {},
  };
  return activeTurn;
}

function endTurn(turn) {
  if (activeTurn === turn) activeTurn = null;
}

/** Is the assistant currently answering (thinking, streaming or speaking)? */
export function isTurnActive() {
  return !!activeTurn;
}

/**
 * Stop the answer in flight.
 *
 * Returns true when there was something to stop. The partial answer is kept —
 * the core saves whatever was produced plus an invisible note explaining that
 * the user stopped it, so the next turn has the right context.
 */
export async function stopActiveTurn(reason = 'user') {
  const turn = activeTurn;
  stopSpeaking();
  stopBargeInMonitor();

  if (!turn) return false;
  activeTurn = null;

  try {
    turn.controller.abort();
  } catch (_) { /* already settled */ }

  clearDockStep();
  setAgentAwaiting(false);
  setSphereState('idle');

  // Best-effort: the core either aborts the run (and writes the note itself)
  // or annotates the turn that already finished. A failure here must never
  // block the user's next question.
  void apiFetch('/api/agent/stop', {
    method: 'POST',
    authRedirect: false,
    body: JSON.stringify({
      turn_id: turn.id,
      conversation_id: turn.conversationId || currentConversationId() || undefined,
    }),
  }).catch(() => {});

  try {
    turn.handlers.onStopped?.(reason);
  } catch (_) { /* UI cleanup is best-effort */ }
  return true;
}

/**
 * Add a message to the answer in flight (steering): the core hands it to the
 * model before its next step. Resolves to 'sent', or 'over' when there is no
 * running turn left to take it (the caller then sends it as a new question).
 */
export async function steerActiveTurn(message) {
  const turn = activeTurn;
  if (!turn) return 'over';
  try {
    await apiFetch('/api/agent/steer', {
      method: 'POST',
      authRedirect: false,
      body: JSON.stringify({ turn_id: turn.id, message }),
    });
    return 'sent';
  } catch (_) {
    return 'over';
  }
}

/* ── Chat history (resumable conversations) ─────────────────── */

const CONVERSATION_KEY = 'chat.conversation';

/** Conversation is scoped per traveler so switching accounts never leaks a
 *  thread, and each user keeps their own "current" chat. */
function conversationKey() {
  const id = getTraveler()?.id;
  return id ? `${CONVERSATION_KEY}.${id}` : CONVERSATION_KEY;
}

export function currentConversationId() {
  return localStorage.getItem(conversationKey()) || null;
}

export function setCurrentConversation(id) {
  const before = currentConversationId();
  if (id) localStorage.setItem(conversationKey(), id);
  else localStorage.removeItem(conversationKey());
  // Another chat: its own model choice and gauge.
  if ((id || null) !== before) void syncChatModel(id || null);
}

/** Start a fresh chat (the next message opens a new conversation). */
export function newChat() {
  setCurrentConversation(null);
}

export async function listConversations() {
  try {
    const res = await apiFetch('/api/chat/conversations');
    return res?.data || [];
  } catch {
    return [];
  }
}

export async function loadConversationMessages(id) {
  try {
    const res = await apiFetch(`/api/chat/conversations/${encodeURIComponent(id)}`);
    return res?.data || [];
  } catch {
    return [];
  }
}

export async function removeConversation(id) {
  try {
    await apiFetch(`/api/chat/conversations/${encodeURIComponent(id)}`, { method: 'DELETE' });
    if (currentConversationId() === id) setCurrentConversation(null);
    return true;
  } catch {
    return false;
  }
}

async function readAgentStream(res, onStep, onThinking, onApproval, onArtifact, onTool, onAsk) {
  if (!res.body) {
    throw new ApiError(t('agent.streamUnavailable', null, 'The assistant is unavailable'), 500);
  }

  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';

  try {
    while (true) {
      let next;
      try {
        next = await reader.read();
      } catch (error) {
        // The connection dropped mid-answer (a phone's screen went off, a
        // remote link failed): the turn goes on on the machine.
        if (error?.name === 'AbortError') throw error;
        throw lostStream();
      }
      const { done, value } = next;
      if (done) break;
      buffer += decoder.decode(value, { stream: true });

      const chunks = buffer.split('\n\n');
      buffer = chunks.pop() || '';

      for (const chunk of chunks) {
        const dataLine = chunk.split('\n').find((line) => line.startsWith('data:'));
        if (!dataLine) continue;

        let event;
        try {
          event = JSON.parse(dataLine.replace(/^data:\s*/, ''));
        } catch {
          continue;
        }

        if (event.type === 'step' && event.message) {
          onStep?.({ key: event.key, params: event.params, message: event.message, action: event.action });
        } else if (event.type === 'thinking' && event.message) {
          onThinking?.(event.message);
        } else if (event.type === 'approval' && event.request_id) {
          // The turn is parked until this is answered: show the command card,
          // then reply through `/api/agent/approve`.
          onApproval?.({
            requestId: event.request_id,
            action: event.action,
            command: event.command,
          });
        } else if (event.type === 'ask' && event.request_id) {
          // A question, a plan or a choice: the turn is parked until the card
          // is answered through `/api/agent/answer`.
          onAsk?.(event);
        } else if (event.type === 'artifact' && event.data) {
          onArtifact?.(event.data);
        } else if (event.type === 'tool' && event.action) {
          // A finished tool's card record (toolCards.js renders it).
          onTool?.(event);
        } else if (event.type === 'done') {
          return event.data;
        } else if (event.type === 'error') {
          throw new ApiError(event.message || t('agent.failed', null, 'The assistant ran into an error'), 500);
        }
      }
    }
  } finally {
    // A finished turn must release its slot in Chromium's six-connection
    // HTTP/1.1 budget immediately: an abandoned reader keeps the response open.
    try { await reader.cancel(); } catch (_) { /* already closed */ }
  }

  throw lostStream();
}

/** The stream ended without its answer: the turn may still be running. */
function lostStream() {
  const error = new ApiError(t('agent.streamEnded', null, 'The assistant stopped responding unexpectedly'), 500);
  error.lost = true;
  return error;
}

const LOST_POLL_MS = 4000;
const LOST_WAIT_MS = 2 * 60 * 60 * 1000;

/**
 * Wait for a turn whose stream was lost: the server keeps running it, so ask
 * `/api/agent/turn/{id}` until it is over (or unknown: long finished), then
 * hand back its chat. Network failures while asking just retry. `null` when
 * the turn was stopped or replaced meanwhile.
 */
async function waitForLostTurn(turn, onApproval, onAsk) {
  const until = Date.now() + LOST_WAIT_MS;
  const shown = new Set();
  while (Date.now() < until) {
    if (activeTurn !== turn) return null;
    try {
      const res = await apiFetch(`/api/agent/turn/${encodeURIComponent(turn.id)}`);
      const d = res?.data;
      if (d && (!d.known || !d.running)) return d.conversation_id || turn.conversationId || currentConversationId();
      // A card the turn waits on that the lost stream never showed.
      for (const a of d?.approvals || []) {
        if (shown.has(a.request_id)) continue;
        shown.add(a.request_id);
        onApproval?.({ requestId: a.request_id, action: a.action, command: a.command, turnId: turn.id });
      }
      for (const q of d?.asks || []) {
        if (shown.has(q.request_id)) continue;
        shown.add(q.request_id);
        onAsk?.({ ...q, type: 'ask', turnId: turn.id });
      }
    } catch (_) {
      // Still offline: try again.
    }
    await new Promise((r) => setTimeout(r, LOST_POLL_MS));
  }
  return turn.conversationId || currentConversationId();
}

async function requestAgent(body, onStep, signal, onThinking, onApproval, onArtifact, onTool, onAsk) {
  const res = await apiRequest('/api/agent', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
    signal,
  });

  if (res.status === 401) {
    throw new ApiError(t('agent.sessionExpired', null, 'Session expired. Please sign in again'), 401);
  }

  const contentType = res.headers.get('content-type') || '';
  if (contentType.includes('text/event-stream')) {
    if (!res.ok) {
      const text = await res.text();
      throw new ApiError(text || res.statusText, res.status);
    }
    return readAgentStream(res, onStep, onThinking, onApproval, onArtifact, onTool, onAsk);
  }

  const text = await res.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = null;
  }

  if (!res.ok) {
    throw new ApiError(data?.error || text || res.statusText, res.status);
  }
  return data;
}

/**
 * A status line from the run: either an SSE step (`{ key, params, message }`)
 * or a local string. The key, when present, is the catalogue entry to show —
 * `message` stays the English fallback. The image/song tools are recognised by
 * their key (the English prefix is a backstop for a server without keys).
 */
function handleAgentStep(step) {
  const { key, params, message, action } =
    typeof step === 'string' ? { message: step } : (step || {});
  if (typeof message !== 'string') return;
  // The image tool reserves a visible slot for the picture that is coming.
  if (key === 'step.renderingImage' || message.startsWith('Rendering image')) {
    showImagePlaceholder();
  }
  // The song tool does the same for the track.
  if (key === 'step.composingSong' || message.startsWith('Composing the song')) {
    showSongPlaceholder();
  }
  setDockStep(key ? t(key, params, message) : message, { action });
}

/** The AI chose a plugin window to surface (show_plugin tool). */
function handleFocusPlugin(res) {
  if (res?.focus_plugin) {
    window.dispatchEvent(new CustomEvent('plugin:focus', { detail: { name: res.focus_plugin } }));
  }
}

/** The AI asked for a generated file to open in its plugin window. */
function openFileFromAgent(res) {
  const file = res?.open_file;
  if (!file?.plugin || !file?.path) return;
  // Open the file the same way Files double-click does: activate the plugin,
  // park the pending open, then let its surface import the file.
  import('./files.js')
    .then((m) => m.openWithPlugin({ plugin: file.plugin, path: file.path, name: file.name }))
    .catch(() => {});
}

function setAgentAwaiting(on) {
  document.body.classList.toggle('agent-awaiting', on);
}

/** Plugin windows react to tool outcomes here (e.g. radio stops playback). */
function dispatchAgentActions(res) {
  const actions = res?.actions_taken || [];
  // Park a copy so freshly-loaded plugin surfaces (activated in the same
  // response) can catch up — their wireEvents hook runs after this dispatch.
  window.__lastAgentActions = actions;
  window.dispatchEvent(new CustomEvent('agent:actions', { detail: actions }));
  // The AI turned a plugin on/off — re-evaluate plugin windows, keyboard,
  // HUD chrome and traveler surfaces immediately. Activation does not open the
  // window: the assistant surfaces one only when asked (show_plugin), so a tool
  // call never rearranges the desktop on its own.
  const touchedPlugins = actions.some(
    (a) => a?.action === 'plugin_activate' || a?.action === 'plugin_deactivate',
  );
  if (touchedPlugins) {
    window.dispatchEvent(new CustomEvent('plugins:changed'));
  }
}

/** Render any `notification` a plugin tool attached to its outcome data. */
function surfaceNotifications(res) {
  const actions = res?.actions_taken || [];
  for (const a of actions) {
    const n = a?.data?.notification;
    if (!n || typeof n !== 'object') continue;
    const detail = { ...n };
    // A plugin notification shows the plugin's own icon (web/icon.svg).
    if (n.plugin) {
      detail.icon = pluginIconEl(n.plugin, { size: 18 });
      if (!detail.app) {
        detail.app = n.plugin.charAt(0).toUpperCase() + n.plugin.slice(1);
      }
    }
    window.dispatchEvent(new CustomEvent('app:notify', { detail }));
  }
}

// Guards the transient reply banner: an early send's hide-timer must not
// blank the reply of a newer send that overtook it.
let replyToken = 0;

export async function sendToAgent(message, mode, context, correction = false) {
  setAgentAwaiting(true);
  setSphereState('processing');
  handleAgentStep(t('chat.thinkingPending', null, 'Thinking…'));

  const turn = beginTurn();
  // Keep the microphone open while the assistant works: speaking over it is
  // how the user changes their mind mid-answer (see the voice:barge-in wiring).
  startBargeInMonitor().then(() => {
    if (activeTurn !== turn) stopBargeInMonitor();
  });

  try {
    const res = await requestAgent(
      buildAgentBody(message, mode, context, true, turn.id, correction),
      handleAgentStep,
      turn.controller.signal,
      undefined,
      undefined,
      handleAgentArtifact,
      // The chat panel may be closed while the user speaks: the cards still
      // land in the thread, so they are there when it opens.
      appendToolCard,
    );

    if (activeTurn !== turn) return null; // stopped while waiting
    if (res?.conversation_id) {
      setCurrentConversation(res.conversation_id);
      turn.conversationId = res.conversation_id;
    }
    if (res?.context) setContextUse(res.context);

    await ingestAgentArtifacts(res.artifacts);

    await handleNavigation(res);

    handleFocusPlugin(res);
    openFileFromAgent(res);
    dispatchAgentActions(res);
    surfaceNotifications(res);

    await syncTripsAfterAgent(res);

    // A stop during any of the above must not speak or re-arm the UI.
    if (activeTurn !== turn) return null;

    // The answer has arrived: retire the status line before it is spoken, so
    // nothing sits above the voice bar while the assistant talks.
    clearDockStep();
    clearImagePlaceholder();
    clearSongPlaceholder();
    setSphereState('speaking');

    // Voice modes: the answer is spoken and saved to the chat — it is NOT
    // echoed in a bubble. The voice bar reacting to the playback IS the feedback.
    // A markdown image (the generate_image reply) or the song link
    // (generate_song) belongs to the chat only — never read them aloud.
    try {
      const spoken = (res.reply || '')
        .replace(/!\[[^\]]*\]\([^)]*\)/g, '')
        .replace(/\[[^\]]*\]\(\/api\/songgen\/tracks\/[^)]*\)/g, '')
        .trim();
      await speak(spoken, getVoiceLang());
    } catch (ttsErr) {
      window.dispatchEvent(new CustomEvent('app:toast', {
        detail: {
          message: ttsErr?.message || t('voice.playbackUnavailable', null, 'Voice playback unavailable'),
          type: 'error',
        },
      }));
    }
    if (activeTurn === turn) setSphereState('idle');

    return res;
  } catch (e) {
    // The user stopped it: not an error, and the core has already recorded it.
    if (e?.name === 'AbortError' || activeTurn !== turn) return null;
    setSphereState('error');
    const msg = e.message || t('agent.unavailable', null, 'Assistant unavailable');
    window.dispatchEvent(new CustomEvent('app:toast', {
      detail: { message: msg, type: 'error' },
    }));
    const replyEl = document.getElementById('reply-text');
    const token = ++replyToken;
    if (replyEl) {
      replyEl.textContent = msg;
      replyEl.classList.remove('hidden');
    }
    setTimeout(() => {
      // A newer send took over the banner — leave it alone.
      if (token !== replyToken) return;
      setSphereState('idle');
      replyEl?.classList.add('hidden');
    }, 3000);
    throw e;
  } finally {
    endTurn(turn);
    stopBargeInMonitor();
    clearDockStep();
    clearImagePlaceholder();
    clearSongPlaceholder();
    setAgentAwaiting(false);
  }
}

/**
 * Answer the terminal command the turn is waiting on:
 * `allow` this one, `deny` it, or `allow_chat` for every command in this chat.
 */
export async function respondToApproval({ turnId, requestId, decision }) {
  return apiFetch('/api/agent/approve', {
    method: 'POST',
    body: JSON.stringify({
      turn_id: turnId,
      request_id: requestId,
      decision,
    }),
  });
}

/**
 * Answer the question, plan or choice card the turn is waiting on:
 * the option picked, the text typed, or both.
 */
export async function respondToAsk({ turnId, requestId, option, text }) {
  return apiFetch('/api/agent/answer', {
    method: 'POST',
    body: JSON.stringify({
      turn_id: turnId,
      request_id: requestId,
      option: option || null,
      text: text || null,
    }),
  });
}

/** Text compose mode: streams reply into compose panel */
export async function sendToAgentCompose(message, context, { onStream, onDone, onError, onStopped, onThinking, onApproval, onAsk, onRecovered }) {
  onStream?.('');
  setAgentAwaiting(true);
  setSphereState('processing');
  handleAgentStep(t('chat.thinkingPending', null, 'Thinking…'));

  const turn = beginTurn();
  turn.handlers.onStopped = onStopped;

  const body = buildAgentBody(message, 'single', context, false, turn.id);
  // The text chat can render the terminal allow/deny card mid-turn; a turn
  // without this flag never runs an unapproved command.
  body.approve_tools = true;
  // It can show a question, plan or choice card too; a turn without this
  // flag asks aloud (voice) or in its reply.
  body.ask_cards = true;

  try {
    const res = await requestAgent(
      body,
      handleAgentStep,
      turn.controller.signal,
      onThinking,
      (approval) => onApproval?.({ ...approval, turnId: turn.id }),
      handleAgentArtifact,
      appendToolCard,
      (ask) => onAsk?.({ ...ask, turnId: turn.id }),
    );

    if (activeTurn !== turn) return null; // stopped while waiting
    if (res?.conversation_id) {
      setCurrentConversation(res.conversation_id);
      turn.conversationId = res.conversation_id;
    }
    if (res?.context) setContextUse(res.context);

    clearImagePlaceholder();
    await streamText(res.reply || '', onStream, 12, () => activeTurn !== turn);
    if (activeTurn !== turn) return null;

    // Generated images/tracks are chat elements of their own, built from the
    // tool payload rather than the (server-stripped) markdown.
    renderAgentMedia(res.actions_taken);

    await ingestAgentArtifacts(res.artifacts);

    await handleNavigation(res);

    handleFocusPlugin(res);
    openFileFromAgent(res);
    dispatchAgentActions(res);
    surfaceNotifications(res);

    await syncTripsAfterAgent(res);

    if (activeTurn !== turn) return null;
    onDone?.(res);
    return res;
  } catch (e) {
    if (e?.name === 'AbortError' || activeTurn !== turn) return null;
    if (e?.lost || e instanceof TypeError) {
      // The answer goes on on the machine: keep the working look, wait for
      // it, then show the chat as saved.
      const conversationId = await waitForLostTurn(turn, onApproval, onAsk);
      if (conversationId === null || activeTurn !== turn) return null;
      if (conversationId) setCurrentConversation(conversationId);
      onRecovered?.();
      return null;
    }
    const msg = e.message || t('agent.unavailable', null, 'Assistant unavailable');
    setSphereState('error');
    setTimeout(() => setSphereState('idle'), 2000);
    onError?.(msg);
    return null;
  } finally {
    endTurn(turn);
    clearDockStep();
    clearImagePlaceholder();
    setAgentAwaiting(false);
  }
}
