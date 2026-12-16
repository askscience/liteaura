import { apiFetch } from '../api.js';
import { button, iconButton, select, progress, formDialog, confirmDialog, toast } from '../../ui/index.js';
import { t } from '../i18n.js';
import { loadUserPreferences, getAiProvider, getOpenAiBaseUrl } from '../preferences.js';
import { el, field } from './controls.js';

/**
 * Settings › Assistant › Local model: Qwen4 on an AMD RDNA1 Radeon through
 * Strata (`services/local_ai.rs`). The server decides everything (hardware,
 * download, conversion, the engine config); this card shows the state and
 * calls. It stays out of the page on a machine without such a card.
 */

const GB = 1e9;
const gb = (n) => (n / GB).toFixed(n >= 100 * GB ? 0 : 1);
export const IDLE = [0, 5, 10, 30, 60];

export function createLocalModelField({ on, cleanups, onUsed }) {
  const body = el('div', 'settings-local-ai');
  const wrap = field(t('settings.assistant.local.title', null, 'Local model'), body, { id: 'settings-ai-local' });
  wrap.classList.add('hidden');
  let timer = 0;
  let alive = true;
  cleanups.push(() => { alive = false; clearTimeout(timer); });

  const call = async (path, opts) => {
    try {
      return await apiFetch(`/api/ai/local${path}`, opts);
    } catch (e) {
      toast(e.message || String(e), { type: 'error' });
      return null;
    }
  };

  async function install(st) {
    let password = null;
    if (!st.package) {
      const v = await formDialog({
        title: t('settings.assistant.local.installTitle', null, 'Install the local model'),
        note: t('settings.assistant.local.passwordNote', null, 'The engine is a system package: the administrator password installs it. Then about 35 GB come from Hugging Face.'),
        fields: [{ name: 'password', label: t('settings.assistant.local.password', null, 'Administrator password'), type: 'password', autocomplete: 'current-password' }],
        submit: { label: t('settings.assistant.local.install', null, 'Install'), icon: 'ui/download' },
      });
      if (!v) return;
      password = v.password || '';
    }
    await call('/install', { method: 'POST', body: JSON.stringify({ password }) });
    refresh();
  }

  function line(text, cls = 'settings-hint') {
    return el('p', cls, text);
  }

  function jobText(j) {
    const pct = j.total ? ` ${gb(j.done)} / ${gb(j.total)} GB` : '';
    const rate = j.rate ? ` · ${(j.rate / 1e6).toFixed(0)} MB/s` : '';
    switch (j.phase) {
      case 'package': return t('settings.assistant.local.phasePackage', null, 'Installing the engine…');
      case 'checking': return t('settings.assistant.local.phaseChecking', { file: j.item }, `Checking ${j.item}…`) + pct;
      case 'download': return t('settings.assistant.local.phaseDownload', { file: j.item }, `Downloading ${j.item}`) + pct + rate;
      case 'convert': return t('settings.assistant.local.phaseConvert', { step: j.item }, `Converting the model (${j.item})…`);
      default: return '';
    }
  }

  function render(st) {
    body.textContent = '';
    const hw = st.hardware || {};
    const gpu = hw.gpu;
    const busy = ['package', 'checking', 'download', 'convert'].includes(st.job?.phase);
    // Not this kind of machine, and nothing installed: no card at all.
    const relevant = gpu || st.package || st.model_ready || st.suggested;
    wrap.classList.toggle('hidden', !relevant);
    if (!relevant) return;

    const parts = [`Qwen4 35B · Strata`];
    if (gpu) parts.push(`${gpu.name} · ${gb(gpu.vram)} GB`);
    if (hw.ram) parts.push(`${Math.round(hw.ram / 2 ** 30)} GB RAM`);
    body.appendChild(line(parts.join(' · '), 'settings-local-ai-head'));

    if (busy) {
      const j = st.job;
      const bar = progress({ value: j.total ? (100 * j.done) / j.total : 0 });
      const row = el('div', 'settings-local-ai-row');
      row.append(bar, iconButton({ icon: 'ui/close', label: t('settings.assistant.local.cancel', null, 'Cancel'), onClick: async () => { await call('/cancel', { method: 'POST' }); refresh(); } }));
      body.append(line(jobText(j)), row);
      return;
    }
    if (st.job?.phase === 'failed' && st.job.error) body.appendChild(line(st.job.error, 'settings-hint settings-error'));

    if (!st.model_ready) {
      if (hw.problems?.length) {
        for (const p of hw.problems) body.appendChild(line(p, 'settings-hint settings-error'));
        return;
      }
      for (const w of hw.warnings || []) body.appendChild(line(w));
      body.appendChild(line(st.job?.phase === 'cancelled'
        ? t('settings.assistant.local.resume', null, 'Stopped. Install again to resume the download.')
        : t('settings.assistant.local.about', { gb: Math.round(st.download_bytes / GB) }, `Runs on this computer, offline. About ${Math.round(st.download_bytes / GB)} GB from Hugging Face; files you already have are reused.`)));
      body.appendChild(button({ icon: 'ui/download', label: t('settings.assistant.local.install', null, 'Install'), size: 'sm', onClick: () => install(st) }));
      return;
    }

    const state = {
      stopped: t('settings.assistant.local.stopped', null, 'Ready. It starts when the assistant needs it.'),
      unloaded: t('settings.assistant.local.unloaded', null, 'Waiting: the model loads with the next request.'),
      loaded: t('settings.assistant.local.loaded', null, 'Loaded and answering.'),
    }[st.server] || '';
    body.appendChild(line(state));

    const idle = select({
      options: IDLE.map((m) => ({ value: String(m), label: m ? t('settings.assistant.local.idleMin', { n: m }, `${m} min`) : t('settings.assistant.local.idleNever', null, 'Never') })),
      value: String(st.settings?.idle_minutes ?? 10),
      onChange: async (v) => { await call('/settings', { method: 'PUT', body: JSON.stringify({ idle_minutes: Number(v) }) }); refresh(); },
    });
    const idleRow = el('div', 'settings-local-ai-idle');
    idleRow.append(el('span', 'settings-local-ai-label', t('settings.assistant.local.idle', null, 'Free the memory after')), idle);
    body.appendChild(idleRow);

    const actions = el('div', 'settings-local-ai-row');
    const inUse = getAiProvider() === 'openai' && getOpenAiBaseUrl().replace(/\/+$/, '') === st.base_url;
    if (!inUse) actions.append(button({
        icon: 'ui/check', size: 'sm', variant: 'secondary',
        label: t('settings.assistant.local.use', null, 'Use it'),
        onClick: async () => {
          await call('/install', { method: 'POST', body: '{}' });
          setTimeout(async () => { await loadUserPreferences(); onUsed?.(); refresh(); }, 800);
        },
      }));
    actions.append(
      st.server !== 'stopped'
        ? iconButton({ icon: 'ui/stop', label: t('settings.assistant.local.stop', null, 'Stop and free the memory'), onClick: async () => { await call('/stop', { method: 'POST' }); refresh(); } })
        : iconButton({ icon: 'ui/power', label: t('settings.assistant.local.start', null, 'Start now'), onClick: async () => { await call('/start', { method: 'POST' }); refresh(); } }),
      iconButton({
        icon: 'ui/trash',
        label: t('settings.assistant.local.remove', null, 'Delete the model'),
        onClick: async () => {
          const ok = await confirmDialog(t('settings.assistant.local.removeAsk', null, 'Delete the local model? About 35 GB are freed; installing it again downloads them again.'));
          if (ok) { await call('', { method: 'DELETE' }); refresh(); }
        },
      }),
    );
    body.appendChild(actions);
  }

  async function refresh() {
    clearTimeout(timer);
    const res = await apiFetch('/api/ai/local').catch(() => null);
    if (!alive) return;
    const st = res?.data;
    if (st) render(st);
    const busy = st && ['package', 'checking', 'download', 'convert'].includes(st.job?.phase);
    timer = setTimeout(refresh, busy ? 1500 : 8000);
    if (st?.job?.phase === 'done' && !refresh.doneSeen) {
      refresh.doneSeen = true;
      await loadUserPreferences();
      onUsed?.();
    }
  }
  on(document, 'visibilitychange', () => { if (!document.hidden) refresh(); });
  void refresh();
  return wrap;
}
