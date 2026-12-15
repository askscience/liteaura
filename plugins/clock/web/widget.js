/**
 * widget.js: Clock's desktop widget (see web/js/widgets/widgetHost.js for
 * the contract and widgets.json for its sizes).
 *
 *   alarms  2x1  the one thing that matters now: a running timer with its
 *                countdown and pause, else the running stopwatch, else the
 *                next alarm with its switch
 *           2x2  the next alarm (time, label, when, switch) over the running
 *                and paused timers and the stopwatch
 *           4x2  the alarm on the left, timers and stopwatch on the right
 *
 * Alarms and timers come from `GET /api/clock/state` (the plugin process
 * keeps them, so they are there with the window closed); the switch sends
 * `PUT /api/clock/alarms/:id { enabled }`, pause and resume
 * `PUT /api/clock/timers/:id { op }`, then `clock:changed` so the window
 * reloads. The stopwatch is this device's (`localStorage` `clock.stopwatch`,
 * written by the window) and is only shown. A tap opens Clock on the view
 * that was tapped (`plugin:focus` with `{ view }`).
 *
 * Countdowns tick every second while something runs and the desktop is
 * visible; the state reloads every minute, on `clock:changed` and when the
 * ringer's `clock:next` reports a change.
 */
import { iconButton, toggle, widgetEmpty, widgetHead, widgetStylesheet, fitRows } from '../../ui/index.js';
import { apiFetch } from '../../js/api.js';
import { getLocale, t } from '../../js/i18n.js';
import {
  formatSpan, maskDays, repeatKind, stopwatchElapsed, stopwatchParse, stopwatchRunning, timerRemaining, untilParts, weekdayNames,
} from './model.js';

const STOPWATCH_KEY = 'clock.stopwatch';
const RELOAD_MS = 60000;
const TICK_MS = 1000;
const IDLE_TICK_MS = 30000;

const T = (key, vars, fallback) => t(`plugin.clock.widget.${key}`, vars, fallback);

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text != null) node.textContent = text;
  return node;
}

function locale() {
  try { return getLocale() || 'en'; } catch { return 'en'; }
}

/** "07:30" or "7:30 AM", following the interface language. */
function clockText(hour, minute) {
  try {
    return new Intl.DateTimeFormat(locale(), { hour: '2-digit', minute: '2-digit' }).format(new Date(2024, 0, 1, hour, minute));
  } catch {
    return `${String(hour).padStart(2, '0')}:${String(minute).padStart(2, '0')}`;
  }
}

/** The alarm's big time: the digits, and AM/PM (where the locale has one)
 *  smaller after them, so a 12-hour time fits a 2x2 card next to its switch. */
function clockInto(node, hour, minute) {
  let parts;
  try {
    parts = new Intl.DateTimeFormat(locale(), { hour: '2-digit', minute: '2-digit' }).formatToParts(new Date(2024, 0, 1, hour, minute));
  } catch {
    node.textContent = clockText(hour, minute);
    return;
  }
  const period = parts.find((p) => p.type === 'dayPeriod');
  const digits = parts.filter((p) => p.type !== 'dayPeriod').map((p) => p.value).join('').trim();
  node.textContent = digits;
  node.classList.toggle('has-period', !!period);
  if (period) node.append(el('span', 'clock-w-period', period.value));
}

function untilText(ms) {
  const { d, h, m } = untilParts(ms);
  if (d > 0) return T('until.dh', { d, h }, 'in {d} d {h} h');
  if (h > 0) return T('until.hm', { h, m }, 'in {h} h {m} min');
  return T('until.m', { m: Math.max(1, m) }, 'in {m} min');
}

function repeatText(alarm) {
  const kind = repeatKind(alarm.days);
  const names = { once: 'Once', daily: 'Every day', weekdays: 'Weekdays', weekends: 'Weekends' };
  if (names[kind]) return T(`repeat.${kind}`, null, names[kind]);
  const days = weekdayNames(locale());
  return maskDays(alarm.days).map((i) => days[i]).join(' ');
}

/** When an alarm rings next (a snooze wins), or null when it is off. */
function alarmAt(a) {
  if (!a?.enabled) return null;
  if (Number.isFinite(a.snoozed_until)) return a.snoozed_until;
  return Number.isFinite(a.next_at) ? a.next_at : null;
}

/** The stopwatch reads whole seconds here (formatSpan rounds a span up). */
function stopwatchText(ms) {
  return formatSpan(Math.floor(Math.max(0, ms) / 1000) * 1000);
}

function readStopwatch() {
  try { return stopwatchParse(localStorage.getItem(STOPWATCH_KEY)); } catch { return stopwatchParse(null); }
}

const alarms = {
  mount(root, ctx) {
    widgetStylesheet(import.meta.url, 'clock-widget-css');
    root.classList.add('clock-w');
    let size = ctx.size;
    let S = { alarms: [], timers: [], skew: 0 };
    let loaded = false;
    let failed = false;
    let pinned = '';          // the alarm on show, kept when it is switched off
    let gen = 0;
    let reloadTimer = 0;
    let tickTimer = 0;
    let tickEvery = 0;
    let painters = [];        // repaint live numbers in place each tick
    let finishing = false;
    let lastNextKey = '';
    let sw = readStopwatch();
    let swKey = JSON.stringify(sw);

    const now = () => Date.now();

    /* ── Data ─────────────────────────────────────────────── */

    async function load() {
      const my = ++gen;
      try {
        const res = await apiFetch('/api/clock/state', { authRedirect: false });
        if (my !== gen) return;
        const data = res?.data || {};
        S = {
          alarms: Array.isArray(data.alarms) ? data.alarms : [],
          timers: Array.isArray(data.timers) ? data.timers : [],
          skew: Number.isFinite(data.now) ? data.now - now() : 0,
        };
        failed = false;
      } catch (_) {
        if (my !== gen) return;
        failed = !loaded;
      }
      loaded = true;
      finishing = false;
      draw();
    }

    function announce() {
      window.dispatchEvent(new CustomEvent('clock:changed', { detail: { source: 'widget' } }));
    }

    async function send(path, body) {
      await apiFetch(path, { method: 'PUT', authRedirect: false, body: JSON.stringify(body) });
      announce();
    }

    /* ── What to show ─────────────────────────────────────── */

    /** The next alarm to ring; with none on, the one on show (or the first). */
    function pickAlarm() {
      const on = S.alarms.filter((a) => alarmAt(a) != null).sort((a, b) => alarmAt(a) - alarmAt(b));
      const shown = on[0] || S.alarms.find((a) => a.id === pinned)
        || [...S.alarms].sort((a, b) => (a.hour * 60 + a.minute) - (b.hour * 60 + b.minute))[0] || null;
      pinned = shown?.id || '';
      return shown;
    }

    /** Running timers first (soonest done first), then the paused ones. */
    function liveTimers() {
      const left = (x) => timerRemaining(x, now(), S.skew);
      return S.timers
        .filter((x) => x.state === 'running' || x.state === 'paused')
        .sort((a, b) => (a.state === b.state ? left(a) - left(b) : a.state === 'running' ? -1 : 1));
    }

    /* ── Pieces ───────────────────────────────────────────── */

    function opener(node, view) {
      node.addEventListener('click', (e) => {
        e.stopPropagation();
        ctx.open({ view });
      });
    }

    function alarmSwitch(a) {
      const sw = toggle({
        checked: !!a.enabled,
        onChange: (on) => {
          a.enabled = on;
          if (!on) a.snoozed_until = null;
          paintAlarmState();
          send(`/api/clock/alarms/${encodeURIComponent(a.id)}`, { enabled: on })
            .then(() => load())
            .catch(() => {
              a.enabled = !on;
              sw.setChecked(!on, { silent: true });
              paintAlarmState();
            });
        },
      });
      sw.classList.add('clock-w-switch');
      sw.setAttribute('aria-label', T('alarmOn', null, 'Alarm on'));
      sw.title = T('alarmOn', null, 'Alarm on');
      // The switch is not a tap on the card.
      sw.addEventListener('click', (e) => e.stopPropagation());
      return sw;
    }

    let paintAlarmState = () => {};

    function alarmBlock(a) {
      const box = el('div', 'clock-w-alarm');
      opener(box, 'alarms');
      const when = el('span', 'clock-w-when');
      box.append(widgetHead({ icon: 'hud/clock', label: a.label || T('alarm', null, 'Alarm'), trailing: when }));
      const line = el('div', 'clock-w-alarm-line');
      const time = el('span', 'clock-w-time');
      clockInto(time, a.hour, a.minute);
      line.append(time, alarmSwitch(a));
      box.append(line);
      const sub = el('span', 'clock-w-sub', repeatText(a));
      if (size.h >= 2 && sub.textContent) box.append(sub);
      paintAlarmState = () => {
        box.classList.toggle('is-off', !a.enabled);
        const at = alarmAt(a);
        if (!a.enabled) when.textContent = T('off', null, 'Off');
        else if (Number.isFinite(a.snoozed_until)) when.textContent = T('snoozed', { time: clockText(new Date(a.snoozed_until).getHours(), new Date(a.snoozed_until).getMinutes()) }, 'Snoozed until {time}');
        else when.textContent = at != null ? untilText(at - S.skew - now()) : '';
      };
      paintAlarmState();
      painters.push(paintAlarmState);
      return box;
    }

    function timerButton(x) {
      const running = x.state === 'running';
      const label = running ? T('pause', null, 'Pause') : T('resume', null, 'Resume');
      return iconButton({
        icon: running ? 'ui/pause' : 'ui/play',
        label,
        size: 'sm',
        className: 'clock-w-btn',
        onClick: (e) => {
          e.stopPropagation();
          x.state = running ? 'paused' : 'running';
          if (running) x.remaining_ms = timerRemaining({ ...x, state: 'running' }, now(), S.skew);
          else x.ends_at = now() + S.skew + (x.remaining_ms || 0);
          draw();
          send(`/api/clock/timers/${encodeURIComponent(x.id)}`, { op: running ? 'pause' : 'resume' })
            .then(() => load())
            .catch(() => load());
        },
      });
    }

    function timerRow(x) {
      const row = el('div', 'clock-w-row');
      row.dataset.state = x.state;
      opener(row, 'timers');
      const text = el('span', 'clock-w-row-text');
      const title = el('span', 'clock-w-row-title', x.label || T('timer', null, 'Timer'));
      text.append(title);
      if (x.state === 'paused') text.append(el('span', 'clock-w-row-sub', T('paused', null, 'Paused')));
      const value = el('span', 'clock-w-count');
      value.setAttribute('role', 'timer');
      const paint = () => {
        const left = timerRemaining(x, now(), S.skew);
        const v = formatSpan(left);
        if (value.textContent !== v) value.textContent = v;
        if (x.state === 'running' && left <= 0 && !finishing) {
          // The server marks it done (and the ringer rings): fetch it.
          finishing = true;
          setTimeout(() => void load(), 800);
        }
      };
      paint();
      painters.push(paint);
      row.append(text, value, timerButton(x));
      return row;
    }

    function stopwatchRow() {
      const row = el('div', 'clock-w-row is-stopwatch');
      opener(row, 'stopwatch');
      const text = el('span', 'clock-w-row-text');
      text.append(el('span', 'clock-w-row-title', T('stopwatch', null, 'Stopwatch')));
      const value = el('span', 'clock-w-count');
      const paint = () => {
        const v = stopwatchText(stopwatchElapsed(sw, now()));
        if (value.textContent !== v) value.textContent = v;
      };
      paint();
      painters.push(paint);
      row.append(text, value);
      return row;
    }

    /** 2x1: one big line for the most pressing thing. */
    function lead(item) {
      const box = el('div', 'clock-w-lead');
      if (item.kind === 'alarm') {
        const block = alarmBlock(item.alarm);
        block.classList.add('is-lead');
        return block;
      }
      const head = el('div', 'clock-w-lead-text');
      const value = el('span', 'clock-w-time');
      if (item.kind === 'timer') {
        const x = item.timer;
        opener(box, 'timers');
        head.append(widgetHead({ icon: 'ui/history', label: x.label || T('timer', null, 'Timer'), trailing: x.state === 'paused' ? T('paused', null, 'Paused') : null }), value);
        value.setAttribute('role', 'timer');
        const paint = () => {
          const left = timerRemaining(x, now(), S.skew);
          value.textContent = formatSpan(left);
          if (x.state === 'running' && left <= 0 && !finishing) {
            finishing = true;
            setTimeout(() => void load(), 800);
          }
        };
        paint();
        painters.push(paint);
        box.append(head, timerButton(x));
      } else {
        opener(box, 'stopwatch');
        head.append(widgetHead({ icon: 'ui/loop', label: T('stopwatch', null, 'Stopwatch') }), value);
        const paint = () => { value.textContent = stopwatchText(stopwatchElapsed(sw, now())); };
        paint();
        painters.push(paint);
        box.append(head);
      }
      return box;
    }

    function draw() {
      painters = [];
      paintAlarmState = () => {};
      root.textContent = '';
      root.dataset.size = `${size.w}x${size.h}`;
      if (!loaded) return;
      if (failed) {
        root.append(widgetEmpty({ icon: 'hud/clock', text: T('unavailable', null, 'Clock not available') }));
        syncTick();
        return;
      }
      const alarm = pickAlarm();
      const timers = liveTimers();
      const swOn = stopwatchRunning(sw);
      if (!alarm && !timers.length && !swOn) {
        const empty = widgetEmpty({ icon: 'hud/clock', text: T('empty', null, 'No alarms or timers') });
        empty.classList.add('clock-w-empty');
        root.append(empty);
        syncTick();
        return;
      }

      if (size.h < 2) {
        const running = timers.find((x) => x.state === 'running');
        const item = running ? { kind: 'timer', timer: running }
          : swOn ? { kind: 'stopwatch' }
            : alarm ? { kind: 'alarm', alarm }
              : { kind: 'timer', timer: timers[0] };
        root.append(lead(item));
        syncTick();
        return;
      }

      const body = el('div', 'clock-w-body');
      if (alarm) body.append(alarmBlock(alarm));
      if (timers.length || swOn) {
        const side = el('div', 'clock-w-side');
        if (!alarm) side.append(widgetHead({ icon: 'ui/history', label: T('timers', null, 'Timers') }));
        const list = el('div', 'clock-w-list');
        for (const x of timers) list.append(timerRow(x));
        if (swOn) list.append(stopwatchRow());
        side.append(list);
        body.append(side);
        root.append(body);
        fitRows(list);
      } else {
        body.classList.add('is-alarm-only');
        root.append(body);
      }
      syncTick();
    }

    /* ── Time ─────────────────────────────────────────────── */

    function tick() {
      // The window writes the stopwatch to localStorage on this same page,
      // where no `storage` event fires: read it again on each tick.
      const next = readStopwatch();
      const key = JSON.stringify(next);
      if (key !== swKey) {
        sw = next;
        swKey = key;
        draw();
        return;
      }
      for (const p of painters) p();
    }

    function syncTick() {
      const live = S.timers.some((x) => x.state === 'running') || stopwatchRunning(sw);
      const every = ctx.visible() ? (live ? TICK_MS : IDLE_TICK_MS) : 0;
      if (every === tickEvery) return;
      clearInterval(tickTimer);
      tickTimer = 0;
      tickEvery = every;
      if (every) tickTimer = setInterval(tick, every);
    }

    function reloadLoop() {
      clearTimeout(reloadTimer);
      void load();
      reloadTimer = setTimeout(reloadLoop, RELOAD_MS);
    }

    function stop() {
      clearTimeout(reloadTimer);
      clearInterval(tickTimer);
      reloadTimer = 0;
      tickTimer = 0;
      tickEvery = 0;
    }

    /* ── Events ───────────────────────────────────────────── */

    const onChanged = (e) => {
      if (e.detail?.source === 'widget') return;
      if (ctx.visible()) void load();
    };
    const onNext = (e) => {
      const d = e.detail || {};
      const key = JSON.stringify([d.next?.id, d.next?.at, (d.ringing || []).map((r) => r.id)]);
      if (key === lastNextKey) return;
      const first = !lastNextKey;
      lastNextKey = key;
      if (!first && ctx.visible()) void load();
    };
    const onAgent = (e) => {
      if ((e.detail || []).some((a) => /^clock_/.test(a?.action || ''))) onChanged({});
    };
    const onStorage = (e) => {
      if (e.key === STOPWATCH_KEY) tick();
    };
    window.addEventListener('clock:changed', onChanged);
    window.addEventListener('clock:next', onNext);
    window.addEventListener('agent:actions', onAgent);
    window.addEventListener('storage', onStorage);
    root.addEventListener('click', () => ctx.open({}));
    const off = ctx.onVisible((on) => {
      if (on) reloadLoop();
      else stop();
    });

    draw();
    if (ctx.visible()) reloadLoop(); else void load();

    return {
      resize(next) {
        size = next;
        draw();
      },
      unmount() {
        gen += 1;
        stop();
        off();
        window.removeEventListener('clock:changed', onChanged);
        window.removeEventListener('clock:next', onNext);
        window.removeEventListener('agent:actions', onAgent);
        window.removeEventListener('storage', onStorage);
      },
    };
  },
};

export default { alarms };
