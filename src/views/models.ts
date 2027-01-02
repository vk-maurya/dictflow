import { selectModel } from "../lib/actions";
import { activeSpeech, processPromptFor, resolveSavedPrompt } from "../lib/derive";
import { isMac } from "../lib/env";
import { esc } from "../lib/format";
import { rerenderView } from "../lib/hooks";
import { ico } from "../lib/icons";
import { api } from "../lib/ipc";
import { refreshModels, refreshProvider, refreshSettings, refreshStatus } from "../lib/loaders";
import { AUDIO_HOSTS, audioHostId, DEFAULT_PROCESS_PROMPT, OPENROUTER_BASE, refineKeyLabel } from "../lib/options";
import { state } from "../lib/store";
import { toast } from "../lib/toast";
import { meter, progressHtml } from "../lib/ui";

export function render(): string {
  const { models, modelFilter, dlBars, textModel } = state;
  const tabs = (["all", "whisper", "parakeet"] as const)
    .map(
      (f) =>
        `<button class="${modelFilter === f ? "active" : ""}" data-mfilter="${f}">${
          f === "all" ? "All" : f === "whisper" ? "Whisper" : "Parakeet"
        }</button>`
    )
    .join("");
  const speech = activeSpeech();
  const cards = models
    .filter((m) => modelFilter === "all" || m.engine === modelFilter)
    .map((m) => {
      const inUse = !speech.online && m.id === (state.settings?.model_id ?? state.status?.model_id);
      const dl = dlBars[m.id] ?? (m.downloading ? { file: "queued…", pct: null } : null);
      const action =
        inUse && m.downloaded
          ? `<button class="ghost small" disabled>In use</button>`
          : dl
            ? `<button class="ghost small" data-cancel-dl="${m.id}">Cancel</button>`
            : !m.downloaded
              ? `<button class="small" data-dl="${m.id}">Download</button>`
              : `<button class="small" data-use="${m.id}">Use</button>`;
      const progress = dl ? progressHtml(m.id, dl.file, dl.pct) : "";
      return `<div class="model-card${inUse ? " active" : ""}">
        <div class="model-top">
          <div><div class="model-name">${esc(m.name)}</div>
          <div class="muted" style="font-size:12px">${esc(m.languages)} • ${esc(m.size_label)}</div></div>
          <span class="badge ${m.engine}">${m.engine === "parakeet" ? "Parakeet" : "Whisper"}</span>
        </div>
        <div class="essence">${esc(m.essence)}</div>
        ${meter("Speed", m.speed)}${meter("Accuracy", m.accuracy)}
        ${progress}
        <div class="row">${action}
          ${m.downloaded ? `<span class="muted" style="font-size:12px">on disk</span><button class="icon-btn" data-del-model="${m.id}" title="Delete model files">${ico("trash")}</button>` : ""}
        </div>
      </div>`;
    })
    .join("");
  const pane = `
    <div class="filter-tabs">
      <button class="${state.modelsPane === "audio" ? "active" : ""}" id="pane-audio">Audio</button>
      <button class="${state.modelsPane === "llm" ? "active" : ""}" id="pane-llm">Text cleanup</button>
    </div>`;
  if (state.modelsPane === "llm") {
    const s = state.settings;
    const be = s?.llm_backend ?? "off";
    const bases = [
      ["off", "Off — rules only"],
      ["s1_mini", "S1-mini — managed on-device cleanup"],
      ["local", "External local server (Ollama / LM Studio)"],
      ["openrouter", "OpenRouter"],
      ["openai_compat", "OpenAI-compatible API"],
      ["anthropic", "Anthropic-compatible API"],
    ];
    const presets: [string, string][] = [
      ["clean", "Clean"],
      ["professional", "Professional"],
      ["casual", "Casual"],
      ["message", "Message"],
      ["bullets", "Bullets"],
      ["custom", "Custom"],
    ];
    const isS1 = be === "s1_mini";
    const isOpenRouter = be === "openrouter";
    const showConn = be !== "off" && !isS1;
    const s1 = textModel;
    const s1Progress = dlBars["s1-mini"];
    const s1Ready = !!s1?.downloaded && !!s1?.runtime_ready;
    const styling = s?.s1_styling ?? "semi-formal";
    const structure = s?.s1_structure ?? "prose";
    const context = s?.s1_context ?? "general";
    return `
      <h1>AI Models</h1>
      <p class="page-sub">Audio models create raw text first. Text cleanup then fixes fillers, spelling, grammar, and punctuation before display and paste.</p>
      ${pane}
      <div class="card provider-card"><h3>Text cleanup</h3>
        <p class="provider-note">S1-mini runs entirely on this computer after Parakeet or Whisper. Remote providers remain optional. Any cleanup failure falls back to DictFlow's local rules.</p>
        <p class="provider-note">${
          !s?.refine_selection_key || s.refine_selection_key === "Off"
            ? "Refine selection is off. Choose a shortcut in Settings to rewrite selected text with this model."
            : `Press <code>${esc(refineKeyLabel(s.refine_selection_key))}</code> to refine selected text with this model. This runs even when Polish after every dictation is off.`
        }</p>
        <div class="radio-list">
          ${bases.map(([v, l]) => `<label class="check"><input type="radio" name="llm-be" value="${v}" ${be === v ? "checked" : ""}> ${l}</label>`).join("")}
        </div>
        ${isS1 ? `
          <div class="model-card${s1?.active ? " active" : ""}">
            <div class="model-top">
              <div><div class="model-name">${esc(s1?.name ?? "S1-mini by Superwhisper")}</div>
              <div class="muted" style="font-size:12px">${esc(s1?.languages ?? "English-only")} • ${esc(s1?.size_label ?? "462 MB model + local runtime")}</div></div>
              <span class="badge s1">Text cleanup</span>
            </div>
            <div class="essence">Removes fillers and false starts, then fixes spelling, capitalization, punctuation, numbers, dates, and email formatting.</div>
            ${s1Progress ? progressHtml("s1-mini", s1Progress.file, s1Progress.pct) : ""}
            <div class="row">
              ${s1?.downloading ? `<button class="ghost small" data-cancel-dl="s1-mini">Cancel</button>` : !s1Ready ? `<button class="small" id="s1-install">Install model and runtime</button>` : `<span class="muted" style="font-size:12px">Ready on this device</span><button class="ghost small" id="s1-remove">Remove</button>`}
            </div>
          </div>
          <div class="provider-grid">
            <label class="field">Writing style<select id="s1-styling">
              ${[["casual","Casual"],["semi-casual","Semi-casual"],["semi-formal","Semi-formal"],["formal","Formal"]].map(([v,l]) => `<option value="${v}" ${styling === v ? "selected" : ""}>${l}</option>`).join("")}
            </select></label>
            <label class="field">Structure<select id="s1-structure">
              ${[["prose","Prose"],["lists","Lists when appropriate"]].map(([v,l]) => `<option value="${v}" ${structure === v ? "selected" : ""}>${l}</option>`).join("")}
            </select></label>
            <label class="field">Context<select id="s1-context">
              ${[["general","General"],["email","Email"]].map(([v,l]) => `<option value="${v}" ${context === v ? "selected" : ""}>${l}</option>`).join("")}
            </select></label>
          </div>
          <div class="set-row">
            <div><b>Clean every English dictation</b><div class="desc">Enabling S1-mini selects English; Parakeet/API transcripts are also language-checked before cleanup.</div></div>
            <input type="checkbox" id="llm-on" ${s?.llm_enabled ? "checked" : ""} ${s1Ready ? "" : "disabled"}>
          </div>
          <p class="provider-note">${esc(s1?.attribution ?? "S1-mini by Superwhisper; Apache 2.0 plus naming clause")}. The runtime listens on loopback only.</p>
        ` : ""}
        ${
          showConn
            ? `<p class="provider-note">${isOpenRouter
              ? `OpenRouter sends cleanup to <code>${OPENROUTER_BASE}</code>. Create a key at openrouter.ai/keys. ${isMac ? "The key stays in DictFlow's private data folder on this Mac." : "The key is stored in Windows Credential Manager."} Model IDs include the provider, such as <code>openai/gpt-4o-mini</code>. A model id ending in <code>:free</code> is often rate-limited and returns HTTP 429.`
              : `${isMac ? "Keys stay in DictFlow's private data folder on this Mac." : "Keys are stored in Windows Credential Manager."} They are kept out of the settings file.`}</p><div class="provider-grid">
          ${isOpenRouter ? "" : `<label class="field">Base URL<input type="text" id="llm-base" value="${esc(s?.llm_api_base ?? "")}" placeholder="http://127.0.0.1:11434/v1"></label>`}
          <label class="field">Model<input type="text" id="llm-model" value="${esc(s?.llm_api_model ?? "")}" placeholder="${isOpenRouter ? "cohere/north-mini-code:free" : "gpt-4o-mini"}" list="${isOpenRouter ? "openrouter-models" : ""}"></label>
          ${isOpenRouter ? `<datalist id="openrouter-models">
            <option value="cohere/north-mini-code:free"></option>
            <option value="dots-studio/dots-3-note-preview:free"></option>
            <option value="openai/gpt-4o-mini"></option>
            <option value="openai/gpt-4.1-mini"></option>
          </datalist>` : ""}
          <label class="field">API key<input type="password" id="llm-key" autocomplete="off" placeholder="${esc(state.provider?.llm_key_masked || (isOpenRouter ? "required" : "optional on localhost"))}"></label>
        </div>`
            : ""
        }
        ${showConn ? `<div class="provider-grid">
          <label class="field">Preset<select id="llm-preset">${presets.map(([v, l]) => `<option value="${v}" ${s?.llm_preset === v ? "selected" : ""}>${l}</option>`).join("")}</select></label>
          <label class="field span-all"><span class="field-head">Process prompt
            <button type="button" class="ghost small" id="llm-prompt-reset">Reset to default</button></span>
            <textarea id="llm-custom" rows="4" placeholder="${esc(DEFAULT_PROCESS_PROMPT)}">${esc(processPromptFor(s?.llm_preset ?? "clean", s?.llm_custom_prompt ?? ""))}</textarea>
            <span class="field-hint">This prompt is sent with every cleanup. If the model host rejects it, DictFlow pastes local cleanup and shows why. Reset restores the Clean preset.</span>
          </label>
        </div>` : ""}
        ${
          showConn
            ? `<div class="set-row">
          <div><b>Polish after every dictation</b><div class="desc">Runs this prompt after local cleanup. Leave off to call the LLM only when cleanup is Medium or High.</div></div>
          <input type="checkbox" id="llm-on" ${s?.llm_enabled ? "checked" : ""}>
        </div>
        <div class="row">
          <button class="small" id="llm-save">Save cleanup</button>
          <button class="ghost small" id="llm-test">Test connection</button>
        </div>`
            : `<div class="row">
          <button class="small" id="llm-save">Save cleanup</button>
          ${isS1 && s1Ready ? `<button class="ghost small" id="llm-test">Test S1-mini</button>` : ""}
        </div>`
        }
      </div>`;
  }
  const s = state.settings;
  const audioBe = s?.audio_backend ?? "local";
  const audioApi = audioBe === "openai_compat";
  const micName = state.settings?.audio_device || state.status?.audio_device || (isMac ? "the system default microphone" : "the Windows default microphone");
  return `
    <h1>AI Models</h1>
    <p class="page-sub">Local catalog stays the default. An OpenAI-compatible speech API is opt-in and sends the recording to that host.</p>
    ${pane}
    <div class="card provider-card"><h3>Speech source</h3>
      <div class="radio-list">
        <label class="check"><input type="radio" name="audio-be" value="local" ${audioBe === "local" ? "checked" : ""}> Local (Parakeet / Whisper on this PC)</label>
        <label class="check"><input type="radio" name="audio-be" value="openai_compat" ${audioBe === "openai_compat" ? "checked" : ""}> OpenAI-compatible API (<code>/v1/audio/transcriptions</code>)</label>
      </div>
      ${
        audioApi
          ? `<p class="provider-note">${isMac ? "The API key stays in DictFlow's private data folder on this Mac." : "The API key is stored in Windows Credential Manager."} Use the <code>/v1</code> root (Groq: <code>https://api.groq.com/openai/v1</code>), not the full <code>/audio/transcriptions</code> path. Test records 1.5 seconds from <b>${esc(micName)}</b> and POSTs only if the clip has speech.</p>
      <div class="provider-grid">
        <label class="field">Host<select id="audio-host">${AUDIO_HOSTS.map((h) => `<option value="${h.id}" ${audioHostId(s?.audio_api_base ?? "") === h.id ? "selected" : ""}>${h.label}</option>`).join("")}</select></label>
        <label class="field">Base URL<input type="text" id="audio-base" value="${esc(s?.audio_api_base ?? "")}" placeholder="https://api.groq.com/openai/v1"></label>
        <label class="field">Model<input type="text" id="audio-model" value="${esc(s?.audio_api_model ?? "")}" placeholder="whisper-large-v3-turbo"></label>
        <label class="field span-all">API key<input type="password" id="audio-key" autocomplete="off" placeholder="${esc(state.provider?.audio_key_masked || "required for cloud")}"></label>
      </div>
      <div class="row">
        <button class="small" id="audio-save">Save audio API</button>
        <button class="ghost small" id="audio-test">Test — speak 1.5s</button>
      </div>`
          : `<p class="provider-note">Dictation uses the downloaded model on this PC. Switch to the API option to send a spoken clip to a remote <code>/v1/audio/transcriptions</code> host.</p>
      <div class="row">
        <button class="small" id="audio-save">Save audio source</button>
      </div>`
      }
    </div>
    <div class="catalog-label">Local models</div>
    <div class="filter-tabs">${tabs}</div>
    <div class="model-grid">${cards || `<div class="empty">No models for this filter.</div>`}</div>`;
}

/** Models-pane controls only; `[data-dl]`, `[data-cancel-dl]` and `[data-pick-mic]` are bound globally. */
export function bind(): void {
  const saveAudioApi = async () => {
    if (!state.settings) return;
    const be = (document.querySelector("input[name=audio-be]:checked") as HTMLInputElement | null)?.value ?? state.settings.audio_backend;
    const res = await api.setSettings({
      ...state.settings,
      audio_backend: be,
      audio_api_base: (document.getElementById("audio-base") as HTMLInputElement | null)?.value ?? state.settings.audio_api_base,
      audio_api_model: (document.getElementById("audio-model") as HTMLInputElement | null)?.value ?? state.settings.audio_api_model,
    });
    if (res) state.settings = res;
    const key = (document.getElementById("audio-key") as HTMLInputElement | null)?.value ?? "";
    if (key.trim()) await api.setProviderSecrets(key, null);
    await refreshProvider();
    await refreshStatus();
    await refreshModels();
    toast("Audio source saved", "success");
    rerenderView();
  };
  const saveLlm = async () => {
    if (!state.settings) return;
    const be = (document.querySelector("input[name=llm-be]:checked") as HTMLInputElement | null)?.value ?? state.settings.llm_backend;
    const resolved = resolveSavedPrompt(
      (document.getElementById("llm-preset") as HTMLSelectElement | null)?.value ?? state.settings.llm_preset,
      (document.getElementById("llm-custom") as HTMLTextAreaElement | null)?.value ?? state.settings.llm_custom_prompt,
    );
    const enabled = (document.getElementById("llm-on") as HTMLInputElement | null)?.checked ?? state.settings.llm_enabled;
    const res = await api.setSettings({
      ...state.settings,
      language: be === "s1_mini" && enabled ? "en" : state.settings.language,
      llm_backend: be,
      llm_api_base: be === "openrouter"
        ? OPENROUTER_BASE
        : (document.getElementById("llm-base") as HTMLInputElement | null)?.value ?? state.settings.llm_api_base,
      llm_api_model: (document.getElementById("llm-model") as HTMLInputElement | null)?.value ?? state.settings.llm_api_model,
      llm_preset: resolved.preset,
      llm_custom_prompt: resolved.custom,
      llm_enabled: enabled,
      s1_styling: (document.getElementById("s1-styling") as HTMLSelectElement | null)?.value ?? state.settings.s1_styling ?? "semi-formal",
      s1_structure: (document.getElementById("s1-structure") as HTMLSelectElement | null)?.value ?? state.settings.s1_structure ?? "prose",
      s1_context: (document.getElementById("s1-context") as HTMLSelectElement | null)?.value ?? state.settings.s1_context ?? "general",
    });
    if (!res) return;
    state.settings = res;
    const key = (document.getElementById("llm-key") as HTMLInputElement | null)?.value ?? "";
    if (key.trim()) await api.setProviderSecrets(null, key);
    await refreshProvider();
    await refreshModels();
    toast("Text cleanup settings saved", "success");
    rerenderView();
  };
  document.querySelectorAll("[data-use]").forEach((b) =>
    (b as HTMLButtonElement).onclick = () => selectModel((b as HTMLButtonElement).dataset.use!)
  );
  document.querySelectorAll("[data-del-model]").forEach((b) =>
    (b as HTMLButtonElement).onclick = async () => {
      const id = (b as HTMLButtonElement).dataset.delModel!;
      const m = state.models.find((x) => x.id === id);
      if (!window.confirm(`Delete ${m?.name ?? id} (${m?.size_label ?? ""}) from disk?`)) return;
      const msg = await api.deleteModel(id);
      if (msg !== null) toast(msg, "success");
      await refreshModels();
      await refreshStatus();
      await refreshSettings();
    }
  );
  document.querySelectorAll("[data-mfilter]").forEach((b) =>
    (b as HTMLButtonElement).onclick = () => {
      state.modelFilter = (b as HTMLButtonElement).dataset.mfilter as typeof state.modelFilter;
      rerenderView();
    }
  );
  document.getElementById("pane-audio")?.addEventListener("click", () => {
    state.modelsPane = "audio";
    rerenderView();
  });
  document.getElementById("pane-llm")?.addEventListener("click", () => {
    state.modelsPane = "llm";
    rerenderView();
  });
  document.getElementById("audio-save")?.addEventListener("click", () => saveAudioApi().catch(() => undefined));
  document.getElementById("audio-host")?.addEventListener("change", () => {
    const host = AUDIO_HOSTS.find((h) => h.id === (document.getElementById("audio-host") as HTMLSelectElement).value);
    const base = document.getElementById("audio-base") as HTMLInputElement | null;
    const model = document.getElementById("audio-model") as HTMLInputElement | null;
    if (!host || host.id === "custom") return;
    if (base) base.value = host.base;
    if (model) model.value = host.model;
    if (state.settings) {
      state.settings.audio_api_base = host.base;
      state.settings.audio_api_model = host.model;
    }
  });
  document.getElementById("llm-save")?.addEventListener("click", () => saveLlm().catch(() => undefined));
  document.getElementById("s1-install")?.addEventListener("click", async () => {
    state.dlBars["s1-mini"] = { file: "starting secure download…", pct: null };
    rerenderView();
    const msg = await api.downloadTextModel();
    delete state.dlBars["s1-mini"];
    await refreshModels();
    if (msg !== null) toast(msg, "success");
  });
  document.getElementById("s1-remove")?.addEventListener("click", async () => {
    if (!window.confirm("Remove S1-mini and its local llama.cpp runtime?")) return;
    const msg = await api.deleteTextModel();
    if (msg !== null) toast(msg, "success");
    await refreshSettings();
    await refreshModels();
  });
  document.querySelectorAll("input[name=audio-be], input[name=llm-be]").forEach((el) => {
    el.addEventListener("change", () => {
      if (!state.settings) return;
      const audioBe = (document.querySelector("input[name=audio-be]:checked") as HTMLInputElement | null)?.value;
      const llmBe = (document.querySelector("input[name=llm-be]:checked") as HTMLInputElement | null)?.value;
      if (audioBe) state.settings.audio_backend = audioBe;
      if (llmBe) state.settings.llm_backend = llmBe;
      const base = document.getElementById("audio-base") as HTMLInputElement | null;
      const model = document.getElementById("audio-model") as HTMLInputElement | null;
      if (base) state.settings.audio_api_base = base.value;
      if (model) state.settings.audio_api_model = model.value;
      const lb = document.getElementById("llm-base") as HTMLInputElement | null;
      const lm = document.getElementById("llm-model") as HTMLInputElement | null;
      const lp = document.getElementById("llm-preset") as HTMLSelectElement | null;
      const lc = document.getElementById("llm-custom") as HTMLTextAreaElement | null;
      const lo = document.getElementById("llm-on") as HTMLInputElement | null;
      if (lb) state.settings.llm_api_base = lb.value;
      if (llmBe === "openrouter") state.settings.llm_api_base = OPENROUTER_BASE;
      if (lm) state.settings.llm_api_model = lm.value;
      if (lp && lc) {
        const resolved = resolveSavedPrompt(lp.value, lc.value);
        state.settings.llm_preset = resolved.preset;
        state.settings.llm_custom_prompt = resolved.custom;
      }
      if (lo) state.settings.llm_enabled = lo.checked;
      const ss = document.getElementById("s1-styling") as HTMLSelectElement | null;
      const st = document.getElementById("s1-structure") as HTMLSelectElement | null;
      const sc = document.getElementById("s1-context") as HTMLSelectElement | null;
      if (ss) state.settings.s1_styling = ss.value;
      if (st) state.settings.s1_structure = st.value;
      if (sc) state.settings.s1_context = sc.value;
      rerenderView();
    });
  });
  document.getElementById("llm-preset")?.addEventListener("change", () => {
    const sel = document.getElementById("llm-preset") as HTMLSelectElement;
    const ta = document.getElementById("llm-custom") as HTMLTextAreaElement | null;
    if (!ta) return;
    if (sel.value === "custom") {
      ta.value = state.settings?.llm_custom_prompt?.trim() || processPromptFor("clean", "");
    } else {
      ta.value = processPromptFor(sel.value, "");
    }
  });
  document.getElementById("llm-prompt-reset")?.addEventListener("click", async () => {
    const sel = document.getElementById("llm-preset") as HTMLSelectElement | null;
    const ta = document.getElementById("llm-custom") as HTMLTextAreaElement | null;
    const def = state.provider?.default_prompt || DEFAULT_PROCESS_PROMPT;
    if (sel) sel.value = "clean";
    if (ta) ta.value = def;
    if (state.settings) {
      state.settings.llm_preset = "clean";
      state.settings.llm_custom_prompt = "";
    }
    await saveLlm();
  });
  document.getElementById("audio-test")?.addEventListener("click", async () => {
    await saveAudioApi();
    toast("Speak now — recording 1.5 seconds", "info");
    const btn = document.getElementById("audio-test") as HTMLButtonElement | null;
    if (btn) {
      btn.disabled = true;
      btn.textContent = "Listening…";
    }
    const msg = await api.testAudioApi();
    if (btn) {
      btn.disabled = false;
      btn.textContent = "Test — speak 1.5s";
    }
    if (msg !== null) toast(msg, "success");
    else if (btn) rerenderView();
  });
  document.getElementById("llm-test")?.addEventListener("click", async () => {
    await saveLlm();
    const msg = await api.testLlm();
    if (msg !== null) toast(msg, "success");
  });
}
