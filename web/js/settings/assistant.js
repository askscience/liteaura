import { apiFetch } from '../api.js';
import { input, select, toggleRow, revealRegion, disposeMotion, iconButton, row, promptDialog, confirmDialog, toast } from '../../ui/index.js';
import { t, tp } from '../i18n.js';
import { getAiName, setAiName, getAiProvider, setAiProvider, getOllamaModel, setOllamaModel, getOpenAiBaseUrl, setOpenAiBaseUrl, getOpenAiApiKey, setOpenAiApiKey, getOpenAiModel, setOpenAiModel, flushPreferencesNow, getSummaryModel, setSummaryModel, isAiEnabled, setAiEnabled, loadUserPreferences, getThinkLevel, setThinkLevel, THINK_LEVELS } from '../preferences.js';
import { el, field, modelPicker as pickerWithTrash } from './controls.js';
import { createLocalModelField, IDLE } from './localModel.js';

/**
 * The models the AI provider offers, as select options with the server's
 * default first (value ''), and the one stored for this user. Shared by this
 * section and the wearable face's settings. Throws when the list cannot load.
 */
export async function loadAiModelChoices() {
  const res = await apiFetch('/api/ai/models');
  const { provider = 'ollama', models = [], default: fallback = '', available = false } = res.data || {};
  const options = [
    { value: '', label: fallback ? t('settings.assistant.defaultModel', { model: fallback }, `Default (${fallback})`) : t('common.defaultServer', null, 'Default (server)') },
    ...models.map((n) => ({ value: n, label: n })),
  ];
  const stored = provider === 'openai' ? getOpenAiModel() : getOllamaModel();
  return { provider, models, fallback, available, options, value: stored && models.includes(stored) ? stored : '' };
}

/** Store the model picked from `loadAiModelChoices` for the provider in use. */
export function setAiModelChoice(provider, value) {
  if (provider === 'openai') setOpenAiModel(value);
  else setOllamaModel(value);
  void flushPreferencesNow();
}

/** Build the assistant section with resources owned by its current mount. */
export function createAssistantSection({ on, cleanups, resources }) {
  function buildAssistant() {
    const nameInput = input({
      value: getAiName(),
      maxlength: 32,
      autocomplete: 'off',
    });
    const nameHint = el('p', 'settings-hint');
    const syncNameHint = () => {
      nameHint.textContent = t('settings.assistant.nameHint', { name: getAiName() }, `Long-press, then say “Hey, ${getAiName()}” to give a voice command.`);
    };
    syncNameHint();
    on(nameInput, 'input', () => {
      setAiName(nameInput.value);
      syncNameHint();
    });

    const provider = select({
      options: [
        { value: 'ollama', label: t('settings.assistant.providerOllama', null, 'Ollama (local)') },
        { value: 'openai', label: t('settings.assistant.providerOpenai', null, 'OpenAI-compatible endpoint') },
      ],
      onChange: async (value) => {
        setAiProvider(value);
        syncProviderUI();
        await flushPreferencesNow();
        void loadAiModels();
        void loadSaved();
      },
    });

    let modelProvider = 'ollama';
    const model = select({ onChange: async (value) => { setOllamaModel(value); syncModelTrash(); await flushPreferencesNow(); void loadSaved(); } });
    model.select.id ||= 'settings-ai-model';
    const modelPicker = pickerWithTrash(model, () => deleteOllamaModel());
    const syncModelTrash = () => modelPicker.show(modelProvider === 'ollama' && !!model.select.value);
    async function deleteOllamaModel() {
      const name = model.select.value;
      if (!name) return;
      const ok = await confirmDialog(t('settings.models.deleteAsk', { model: name }, `Delete ${name}? You can download it again later.`));
      if (!ok) return;
      try {
        await apiFetch(`/api/ai/ollama/models/${encodeURIComponent(name)}`, { method: 'DELETE' });
        setOllamaModel('');
        await flushPreferencesNow();
        toast(t('settings.models.deleted', null, 'Model deleted'), { type: 'info' });
      } catch (e) {
        toast(e.message || t('settings.models.deleteFailed', null, 'Could not delete the model'), { type: 'error' });
      }
      await loadAiModels();
    }
    const modelHint = el('p', 'settings-hint', t('settings.assistant.modelsHint', null, 'Models from your local Ollama server.'));

    const baseUrl = input({ value: getOpenAiBaseUrl(), placeholder: 'https://api.openai.com/v1', autocomplete: 'off' });
    const apiKey = input({ type: 'password', value: getOpenAiApiKey(), placeholder: 'sk-…', autocomplete: 'off' });
    const openaiModel = input({ value: getOpenAiModel(), placeholder: 'gpt-4o-mini', autocomplete: 'off' });
    const openaiHint = el('p', 'settings-hint', t('settings.assistant.openaiModelHint', null, 'The exact model name your endpoint expects.'));
    on(baseUrl, 'input', () => setOpenAiBaseUrl(baseUrl.value));
    on(apiKey, 'input', () => setOpenAiApiKey(apiKey.value));
    on(openaiModel, 'input', () => setOpenAiModel(openaiModel.value));

    const ollamaFields = el('div');
    ollamaFields.append(field(t('settings.assistant.aiModel', null, 'AI model'), modelPicker.wrap, { id: model.select.id }), modelHint);

    const openaiFields = el('div', 'hidden');
    cleanups.push(() => { disposeMotion(ollamaFields); disposeMotion(openaiFields); });
    openaiFields.append(
      field(t('settings.assistant.baseUrl', null, 'Endpoint base URL'), baseUrl),
      field(t('settings.assistant.apiKey', null, 'API key'), apiKey),
      field(t('settings.assistant.model', null, 'Model'), openaiModel),
      openaiHint,
    );

    function syncProviderUI() {
      const isOpenAi = getAiProvider() === 'openai';
      provider.select.value = getAiProvider();
      revealRegion(ollamaFields, !isOpenAi);
      revealRegion(openaiFields, isOpenAi);
    }
    syncProviderUI();

    let serverDefaultModel = '';
    let modelRequest = 0;

    async function loadAiModels() {
      const seq = ++modelRequest;
      try {
        const choices = await loadAiModelChoices();
        if (seq !== modelRequest) return;
        const { provider: who, models, fallback, available } = choices;
        serverDefaultModel = fallback;

        model.setOptions(choices.options);
        model.select.value = choices.value;
        modelProvider = who;
        syncModelTrash();

        if (who === 'openai') {
          modelHint.textContent = '';
          openaiHint.textContent = available
            ? (models.length
              ? tp('settings.assistant.modelsFound', models.length, null, `${models.length} model(s) found at the endpoint.`)
              : t('settings.assistant.endpointReachable', null, 'Endpoint reachable.'))
            : t('settings.assistant.endpointUnreachable', null, 'Could not reach the endpoint yet. Check the base URL and API key.');
        } else {
          openaiHint.textContent = t('settings.assistant.openaiModelHint', null, 'The exact model name your endpoint expects.');
          modelHint.textContent = !available
            ? t('settings.assistant.ollamaOffline', null, 'Ollama is offline, using the server default model.')
            : (!models.length
              ? t('settings.assistant.noModels', null, 'No models found in Ollama. Pull one with: ollama pull llama3.2')
              : t('settings.assistant.modelsHint', null, 'Models from your local Ollama server.'));
        }
      } catch (e) {
        if (seq !== modelRequest) return;
        model.setOptions([{ value: '', label: t('common.defaultServer', null, 'Default (server)') }]);
        syncModelTrash();
        modelHint.textContent = e.status === 404
          ? t('settings.assistant.modelsUnavailable', null, 'Model list unavailable. Restart the server, then reopen Settings.')
          : t('settings.assistant.modelsLoadFailed', null, 'Could not load models, using the server default.');
      }
    }
    void loadAiModels();

    const providerDetails = el('div');
    providerDetails.append(ollamaFields, openaiFields);

    // Saved setups: provider, endpoint, key and model under a name, to switch
    // without typing them again. The server keeps them (and their keys).
    let savedList = [];
    let suggestedName = '';
    const saved = select({ id: 'settings-ai-saved', onChange: (id) => { if (id) void applySaved(id); syncSavedButtons(); } });
    const saveSetup = iconButton({
      icon: 'ui/save',
      label: t('settings.assistant.saveSetup', null, 'Save this setup'),
      onClick: () => void saveCurrent(),
    });
    const deleteSetup = iconButton({
      icon: 'ui/trash',
      label: t('settings.assistant.deleteSetup', null, 'Remove the saved setup'),
      onClick: () => void deleteSaved(),
    });
    const savedRow = row([saved, saveSetup, deleteSetup], { gap: 6, className: 'settings-saved-setups' });
    saved.style.flex = '1';

    function syncSavedButtons() {
      deleteSetup.disabled = !saved.select.value;
      syncSetupDetails();
    }

    // The chosen setup's extras: its window fixed by hand (empty = ask the
    // server) and, for a server on this machine, how to start and stop it, so
    // the chat starts it when it is needed and stops it when idle.
    const ctxInput = input({ type: 'number', placeholder: t('settings.assistant.contextAuto', null, 'Automatic'), autocomplete: 'off' });
    ctxInput.min = '512';
    const ctxHint = el('p', 'settings-hint');
    const startInput = input({ placeholder: '~/strata/terminal/start.sh', autocomplete: 'off' });
    const stopInput = input({ placeholder: 'systemctl --user stop strata', autocomplete: 'off' });
    // How long a local server may sit unused before it is stopped: one time
    // for every local model (the same as the packaged model's card).
    const idleSelect = select({
      options: IDLE.map((m) => ({ value: String(m), label: m ? t('settings.assistant.local.idleMin', { n: m }, `${m} min`) : t('settings.assistant.local.idleNever', null, 'Never') })),
      value: '10',
      onChange: (v) => void apiFetch('/api/ai/local/settings', { method: 'PUT', body: JSON.stringify({ idle_minutes: Number(v) }) })
        .catch((e) => toast(e?.message || String(e), { type: 'error' })),
    });
    const localFields = el('div');
    localFields.append(
      field(t('settings.assistant.startCommand', null, 'Start command'), startInput),
      field(t('settings.assistant.stopCommand', null, 'Stop command'), stopInput),
      field(t('settings.assistant.local.idle', null, 'Free the memory after'), idleSelect),
      el('p', 'settings-hint', t('settings.assistant.startStopHint', null, 'Started when a chat writes to it, stopped after the idle minutes of the local model.')),
    );
    const setupDetails = el('div', 'hidden');
    setupDetails.append(field(t('settings.assistant.contextWindow', null, 'Context window (tokens)'), ctxInput), ctxHint, localFields);
    cleanups.push(() => { disposeMotion(setupDetails); disposeMotion(localFields); });

    const pagesOf = (tokens) => Math.max(1, Math.round(tokens / 500));
    function syncCtxHint() {
      const n = Number(ctxInput.value);
      ctxHint.textContent = n > 0
        ? t('settings.assistant.contextPages', { pages: pagesOf(n) }, `About ${pagesOf(n)} pages of a book.`)
        : t('settings.assistant.contextAutoHint', null, 'Read from the server, or from the known size of the model.');
    }

    function syncSetupDetails() {
      const p = savedList.find((x) => x.id === saved.select.value);
      revealRegion(setupDetails, !!p);
      if (!p) return;
      ctxInput.value = p.context_tokens > 0 ? String(p.context_tokens) : '';
      startInput.value = p.start_command || '';
      stopInput.value = p.stop_command || '';
      revealRegion(localFields, !!p.local);
      if (p.local) {
        void apiFetch('/api/ai/local').then((st) => {
          const m = st?.settings?.idle_minutes ?? st?.data?.settings?.idle_minutes;
          if (m != null) idleSelect.select.value = String(m);
        }).catch(() => {});
      }
      syncCtxHint();
    }

    async function saveExtras() {
      const p = savedList.find((x) => x.id === saved.select.value);
      if (!p) return;
      const body = { context_tokens: Number(ctxInput.value) || 0 };
      if (p.local) { body.start_command = startInput.value.trim(); body.stop_command = stopInput.value.trim(); }
      try {
        await apiFetch(`/api/ai/profiles/${encodeURIComponent(p.id)}`, { method: 'PUT', body: JSON.stringify(body) });
        window.dispatchEvent(new CustomEvent('shiny:ai-profiles-changed'));
      } catch (e) {
        toast(e?.message || t('settings.assistant.setupSaveFailed', null, 'Could not save the setup.'), { type: 'error' });
      }
      await loadSaved();
      void loadSummaryChoices();
    }
    on(ctxInput, 'input', syncCtxHint);
    for (const node of [ctxInput, startInput, stopInput]) on(node, 'change', () => void saveExtras());

    // Long chats are summarized in a few words to stay inside the window: by
    // the chat's own model, or by any saved setup's model (a small one).
    const summarySelect = select({
      onChange: (value) => {
        const [profile, ...rest] = value ? value.split('\u0001') : [''];
        setSummaryModel(profile, rest.join('\u0001'));
        void flushPreferencesNow();
      },
    });
    async function loadSummaryChoices() {
      let list = [];
      try {
        const res = await apiFetch('/api/ai/choices');
        list = res.data?.profiles || [];
      } catch (_) { /* only the default below */ }
      const options = [{ value: '', label: t('settings.assistant.summarySame', null, 'Same model as the chat') }];
      for (const p of list) {
        for (const m of p.models) options.push({ value: `${p.id}\u0001${m}`, label: `${p.name} · ${m}` });
      }
      summarySelect.setOptions(options);
      const cur = getSummaryModel();
      const value = cur.profile ? `${cur.profile}\u0001${cur.model}` : '';
      summarySelect.select.value = options.some((o) => o.value === value) ? value : '';
    }
    void loadSummaryChoices();

    async function loadSaved() {
      try {
        const res = await apiFetch('/api/ai/profiles');
        savedList = res.data?.profiles || [];
        suggestedName = res.data?.suggested_name || '';
      } catch (_) {
        savedList = [];
      }
      const active = savedList.find((p) => p.active);
      saved.setOptions([
        { value: '', label: savedList.length
          ? t('settings.assistant.unsavedSetup', null, 'Current setup (not saved)')
          : t('settings.assistant.noSavedSetups', null, 'No saved setups yet') },
        ...savedList.map((p) => ({ value: p.id, label: p.name })),
      ]);
      saved.select.value = active ? active.id : '';
      syncSavedButtons();
    }

    // The fields show what the preferences hold after a setup was applied.
    function refreshFields() {
      baseUrl.value = getOpenAiBaseUrl();
      apiKey.value = getOpenAiApiKey();
      openaiModel.value = getOpenAiModel();
      syncProviderUI();
      window.dispatchEvent(new CustomEvent('ai:settings'));
      void loadAiModels();
    }

    async function applySaved(id) {
      try {
        await flushPreferencesNow();
        await apiFetch(`/api/ai/profiles/${encodeURIComponent(id)}/apply`, { method: 'POST' });
        await loadUserPreferences();
        refreshFields();
      } catch (e) {
        toast(e?.message || t('settings.assistant.setupApplyFailed', null, 'Could not apply the saved setup.'), { type: 'error' });
      }
      await loadSaved();
    }

    async function saveCurrent() {
      await flushPreferencesNow();
      await loadSaved();
      const name = await promptDialog(t('settings.assistant.setupName', null, 'Name of the setup'), suggestedName);
      if (name == null) return;
      try {
        await apiFetch('/api/ai/profiles', { method: 'POST', body: JSON.stringify({ name }) });
      } catch (e) {
        toast(e?.message || t('settings.assistant.setupSaveFailed', null, 'Could not save the setup.'), { type: 'error' });
      }
      await loadSaved();
    }

    async function deleteSaved() {
      const chosen = savedList.find((p) => p.id === saved.select.value);
      if (!chosen) return;
      const sure = await confirmDialog(t('settings.assistant.deleteSetupConfirm', { name: chosen.name }, `Remove “${chosen.name}” from the saved setups?`));
      if (!sure) return;
      try {
        await apiFetch(`/api/ai/profiles/${encodeURIComponent(chosen.id)}`, { method: 'DELETE' });
      } catch (_) { /* the list below shows what is left */ }
      await loadSaved();
    }

    // Typing in a field changes which saved setup (if any) is the current one.
    for (const node of [baseUrl, apiKey, openaiModel]) {
      on(node, 'change', async () => { await flushPreferencesNow(); void loadSaved(); });
    }
    void loadSaved();

    // Off, the model answers without reasoning first, which on a local model
    // saves seconds a call; low to high is how long it may reason. The chat's
    // brain button switches between off and the last level.
    const levelLabels = {
      off: t('settings.assistant.thinkOff', null, 'Off'),
      low: t('settings.assistant.thinkLow', null, 'Low'),
      medium: t('settings.assistant.thinkMedium', null, 'Medium'),
      high: t('settings.assistant.thinkHigh', null, 'High'),
    };
    const thinkSelect = select({
      label: t('chat.thinking', null, 'Thinking'),
      options: THINK_LEVELS.map((value) => ({ value, label: levelLabels[value] })),
      value: getThinkLevel(),
      onChange: async (value) => {
        setThinkLevel(value);
        await flushPreferencesNow();
      },
    });
    const thinkRow = field(t('chat.thinking', null, 'Thinking'), thinkSelect, { id: 'settings-ai-think' });
    on(window, 'ai:settings', () => { thinkSelect.select.value = getThinkLevel(); });

    const rest = [
      field(t('settings.assistant.name', null, 'Assistant name'), nameInput),
      nameHint,
      field(t('settings.assistant.savedSetups', null, 'Saved setups'), savedRow, { id: 'settings-ai-saved', details: setupDetails }),
      field(t('settings.assistant.summaryModel', null, 'Model for summaries'), summarySelect, {
        id: 'settings-ai-summary',
        hint: t('settings.assistant.summaryHint', null, 'Long chats are summarized in a few words so they stay inside the model\'s window.'),
      }),
      thinkRow,
      field(t('settings.assistant.provider', null, 'AI provider'), provider, {
        details: providerDetails,
        hint: t('settings.assistant.providerHint', null, 'Ollama runs entirely on this device. An OpenAI-compatible endpoint works with OpenAI, OpenRouter, LM Studio, vLLM and other servers.'),
      }),
      // Qwen4 on this machine's Radeon (only shown where it can run).
      createLocalModelField({ on, cleanups, onUsed: () => { refreshFields(); void loadSaved(); } }),
    ];

    // "No slop": the whole assistant can be switched off. Off hides its
    // settings; the voice bar then opens the launcher.
    const syncAiVisibility = () => {
      const on = isAiEnabled();
      for (const node of rest) {
        (node.closest?.('.ui-control-card') || node).classList.toggle('hidden', !on);
      }
    };
    const aiToggle = toggleRow({
      label: t('settings.assistant.enabled', null, 'AI'),
      hint: t('settings.assistant.enabledHint', null, 'Off ("No slop"): no chat, no agent, no voice. The voice bar opens the launcher.'),
      checked: isAiEnabled(),
      onChange: async (checked) => {
        setAiEnabled(checked);
        syncAiVisibility();
        await flushPreferencesNow();
        if (checked) void loadAiModels();
      },
    });
    // The rows are wrapped into cards after this returns.
    requestAnimationFrame(syncAiVisibility);

    return [aiToggle, ...rest];
  }

  /* ── Voice ──────────────────────────────────────────────────── */


  return buildAssistant();
}
