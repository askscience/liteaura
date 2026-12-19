/**
 * widget.js: Screenshot's desktop widget (see web/js/widgets/widgetHost.js
 * for the contract and widgets.json for its sizes).
 *
 *   shot  1x1  one capture button (the whole screen by default; the
 *              settings pick region or window instead)
 *         2x2  the last shot's thumbnail over three round capture buttons
 *              (whole screen, region, window)
 *         4x2  the thumbnail on the left; on the right what was captured,
 *              when and how big, and the three buttons
 *
 * The buttons run the same flow as the window and Print Screen
 * (capture.js `takeScreenshot`: the region is dragged over the frozen
 * screen, the window is clicked), with its notification afterwards. The
 * thumbnail opens the shot in the window's editor (`openInWindow`). The
 * last shot comes from `GET /api/screenshot/shots?limit=1`, reloaded every
 * minute while visible, on `screenshot:taken` and on `screenshot_*`
 * assistant actions. Without a screen to read, or from a remote client, the
 * buttons are off and say why.
 */
import { icon, iconButton, widgetAction, widgetHead, widgetStylesheet } from '../../ui/index.js';
import { apiFetch } from '../../js/api.js';
import { getLocale, t } from '../../js/i18n.js';
import { getStatus, openInWindow, takeScreenshot } from './capture.js';

const REFRESH_MS = 60000;
const MODES = ['full', 'region', 'window'];
const MODE_ICON = { full: 'ui/monitor', region: 'ui/marquee-rect', window: 'ui/window' };

const tr = (key, params, fallback) => t(`plugin.screenshot.${key}`, params, fallback);

const CAPTURE_LABEL = {
  full: () => tr('capture.full', null, 'Capture the whole screen'),
  region: () => tr('capture.region', null, 'Capture a region'),
  window: () => tr('capture.window', null, 'Capture a window'),
};

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text != null) node.textContent = text;
  return node;
}

function modeLabel(s) {
  if (s.mode === 'window') return s.source || tr('mode.window', null, 'Window');
  if (s.mode === 'region') return tr('mode.region', null, 'Region');
  return tr('mode.full', null, 'Whole screen');
}

function timeLabel(iso) {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const locale = getLocale?.() || undefined;
  return d.toDateString() === new Date().toDateString()
    ? d.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' })
    : d.toLocaleString(locale, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
}

const smallMode = (config) => (MODES.includes(config?.mode) ? config.mode : 'full');

const shot = {
  mount(root, ctx) {
    widgetStylesheet(import.meta.url, 'screenshot-widget-css');
    root.classList.add('screenshot-w');
    let size = ctx.size;
    let last = null;
    let status = null;
    let loaded = false;
    let failed = false;
    let busy = false;
    let gen = 0;
    let timer = 0;

    async function load() {
      const my = ++gen;
      try {
        const [res, st] = await Promise.all([
          apiFetch('/api/screenshot/shots?limit=1', { authRedirect: false }),
          getStatus(),
        ]);
        if (my !== gen) return;
        last = res?.data?.shots?.[0] || null;
        status = st;
        failed = false;
      } catch (_) {
        if (my !== gen) return;
        failed = !loaded;
      }
      loaded = true;
      draw();
    }

    /** Why capturing is off here, or '' when it works. */
    function blocked() {
      if (failed) return tr('error.server', null, 'The Screenshot service is not answering');
      if (!status) return '';
      if (status.supported === false) return tr('error.unsupported', null, 'There is no screen to capture');
      if (status.remote) return tr('error.remote', null, 'Screenshots can only be taken on the machine itself');
      return '';
    }

    async function capture(mode) {
      if (busy) return;
      busy = true;
      draw();
      try {
        const taken = await takeScreenshot({ mode, pick: mode === 'window' });
        if (taken) last = taken;
      } finally {
        busy = false;
        draw();
      }
    }

    function captureButton(mode) {
      const why = blocked();
      const btn = iconButton({
        icon: MODE_ICON[mode],
        label: why || CAPTURE_LABEL[mode](),
        iconSize: 18,
        className: 'screenshot-w-btn',
        onClick: (e) => { e?.stopPropagation?.(); void capture(mode); },
      });
      btn.disabled = !!why || busy;
      return btn;
    }

    function buttons() {
      const row = el('div', 'screenshot-w-actions');
      for (const mode of MODES) row.append(captureButton(mode));
      return row;
    }

    function thumb() {
      const box = el(last ? 'button' : 'div', 'screenshot-w-thumb');
      if (!last) {
        box.classList.add('is-empty');
        box.append(icon('ui/image', { size: 22 }));
        if (loaded) box.append(el('span', 'screenshot-w-empty', tr('empty.title', null, 'No screenshots yet')));
        return box;
      }
      box.type = 'button';
      const label = tr('widget.open', null, 'Open in Screenshot');
      box.title = label;
      box.setAttribute('aria-label', label);
      const img = document.createElement('img');
      img.alt = '';
      img.loading = 'lazy';
      img.src = last.thumb_url;
      img.onerror = () => { img.remove(); box.classList.add('is-empty'); box.append(icon('ui/image', { size: 22 })); };
      box.append(img);
      const id = last.id;
      box.addEventListener('click', (e) => {
        e.stopPropagation();
        void openInWindow(id);
      });
      return box;
    }

    function draw() {
      root.textContent = '';
      root.dataset.size = `${size.w}x${size.h}`;
      root.classList.toggle('is-busy', busy);

      if (size.w <= 1 || size.h <= 1) {
        const mode = smallMode(ctx.config);
        const why = blocked();
        const btn = widgetAction({
          icon: MODE_ICON[mode],
          label: why || CAPTURE_LABEL[mode](),
          tone: 'neutral',
          onClick: () => void capture(mode),
        });
        btn.disabled = !!why || busy;
        root.append(btn);
        return;
      }

      if (size.w >= 4) {
        const info = el('div', 'screenshot-w-info');
        info.append(widgetHead({ icon: 'ui/image', label: tr('meta.name', null, 'Screenshot') }));
        const text = el('div', 'screenshot-w-text');
        const why = blocked();
        if (last) {
          text.append(el('span', 'screenshot-w-title', modeLabel(last)));
          text.append(el('span', 'screenshot-w-sub', [timeLabel(last.created_at), `${last.output_width} × ${last.output_height}`].join(' · ')));
        }
        if (why) text.append(el('span', 'screenshot-w-sub is-warn', why));
        info.append(text, buttons());
        root.append(thumb(), info);
        return;
      }

      root.append(thumb(), buttons());
    }

    function tick() {
      clearTimeout(timer);
      void load();
      timer = setTimeout(tick, REFRESH_MS);
    }

    const onTaken = (e) => {
      if (e?.detail?.shot) { last = e.detail.shot; draw(); }
      if (ctx.visible()) void load();
    };
    const onAgent = (e) => {
      if ((e.detail || []).some((a) => /^screenshot_/.test(a?.action || ''))) onTaken({});
    };
    const onConfig = () => draw();
    window.addEventListener('screenshot:taken', onTaken);
    window.addEventListener('agent:actions', onAgent);
    window.addEventListener('screenshot-widget:config', onConfig);
    const off = ctx.onVisible((on) => { if (on) tick(); else clearTimeout(timer); });
    draw();
    if (ctx.visible()) tick(); else void load();

    return {
      resize(next) { size = next; draw(); },
      unmount() {
        gen += 1;
        clearTimeout(timer);
        off();
        window.removeEventListener('screenshot:taken', onTaken);
        window.removeEventListener('agent:actions', onAgent);
        window.removeEventListener('screenshot-widget:config', onConfig);
      },
    };
  },

  /** The 1x1 button: whole screen, region or window. */
  settings(ctx) {
    const current = smallMode(ctx.config);
    const pick = (mode) => () => {
      ctx.setConfig({ mode });
      window.dispatchEvent(new CustomEvent('screenshot-widget:config'));
    };
    return [
      { type: 'heading', label: tr('widget.smallButton', null, 'Button at the smallest size') },
      ...MODES.map((mode) => ({ label: CAPTURE_LABEL[mode](), checked: current === mode, onClick: pick(mode) })),
    ];
  },
};

export default { shot };
