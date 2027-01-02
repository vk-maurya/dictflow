import { open, save } from "@tauri-apps/plugin-dialog";
import { esc } from "../lib/format";
import { rerenderView } from "../lib/hooks";
import { api } from "../lib/ipc";
import { refreshDict } from "../lib/loaders";
import { state } from "../lib/store";
import { toast } from "../lib/toast";

export function render(): string {
  const dictTab = state.dictTab;
  const filtered = state.dict.filter((e) => (dictTab === "snippet") === (e.kind === "snippet"));
  const rows = filtered.length
    ? filtered
        .map(
          (e) => `<div class="dict-row${e.enabled ? "" : " dict-off"}">
        <button class="icon-btn star${e.starred ? " on" : ""}" data-dict-star="${e.id}" title="Star">${e.starred ? "Starred" : "Star"}</button>
        <input type="checkbox" data-dict-toggle="${e.id}" ${e.enabled ? "checked" : ""} title="Enable rule">
        <div class="dict-rule"><b>${esc(e.trigger)}</b><span class="arrow">→</span>${esc(e.replacement) || "<i class='muted'>(delete)</i>"}${e.usage ? ` <span class="muted">×${e.usage}</span>` : ""}</div>
        <button class="icon-btn" data-dict-del="${e.id}">Delete</button>
      </div>`
        )
        .join("")
    : `<div class="empty">${dictTab === "snippet" ? "No snippets yet. Longer expansions live here (email sign-offs, boilerplate)." : "No vocab yet. Example: say “my email” → get “you@example.com”."}</div>`;
  return `
    <h1>Dictionary</h1>
    <p class="page-sub">Vocab is short names and jargon. Snippets are longer expansions. Starred and most-used rise to the top. Runs fully offline.</p>
    <div class="filter-tabs">
      <button class="${dictTab === "vocab" ? "active" : ""}" id="dict-tab-vocab">Vocab</button>
      <button class="${dictTab === "snippet" ? "active" : ""}" id="dict-tab-snippet">Snippets</button>
    </div>
    <div class="card"><h3>Add ${dictTab === "snippet" ? "snippet" : "vocab"}</h3>
      <div class="add-form">
        <label class="field">You say<input type="text" id="dict-trigger" placeholder="${dictTab === "snippet" ? "sign off" : "my email"}" style="min-width:180px"></label>
        <label class="field">Inserted<input type="text" id="dict-repl" placeholder="${dictTab === "snippet" ? "Best regards, …" : "you@example.com"}" style="min-width:180px"></label>
        <label class="check"><input type="checkbox" id="dict-ww" checked> Whole word</label>
        <button id="dict-add">Add</button>
      </div>
    </div>
    <div class="card"><h3>Shortcuts</h3>
      <div class="row">
        <button class="ghost small" id="dict-symbols">Add common symbols (@, .com, #…)</button>
        <button class="ghost small" id="dict-export">Export JSON</button>
        <button class="ghost small" id="dict-import">Import JSON</button>
      </div>
    </div>
    ${rows}`;
}

export function bind(): void {
  (document.getElementById("dict-add") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    const trigger = (document.getElementById("dict-trigger") as HTMLInputElement).value;
    const replacement = (document.getElementById("dict-repl") as HTMLInputElement).value;
    const wholeWord = (document.getElementById("dict-ww") as HTMLInputElement).checked;
    const res = await api.addDictionaryEntry(trigger, replacement, wholeWord, state.dictTab);
    if (res) {
      state.dict = res;
      rerenderView();
      toast("Rule added", "success");
    }
  });
  (document.getElementById("dict-symbols") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    const res = await api.addSymbolPresets();
    if (res) {
      state.dict = res;
      rerenderView();
      toast("Symbol presets added", "success");
    }
  });
  (document.getElementById("dict-export") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    const path = await save({
      defaultPath: "dictflow-dictionary.json",
      filters: [{ name: "JSON", extensions: ["json"] }],
    }).catch(() => null);
    if (typeof path !== "string" || !path) return;
    const msg = await api.exportDictionary(path);
    if (msg !== null) toast(msg, "success");
  });
  (document.getElementById("dict-import") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    const path = await open({
      multiple: false,
      filters: [{ name: "JSON", extensions: ["json"] }],
    }).catch(() => null);
    if (typeof path !== "string" || !path) return;
    const res = await api.importDictionary(path);
    if (res) {
      state.dict = res;
      rerenderView();
      toast(`Imported ${res.length} rules`, "success");
    }
  });
  document.querySelectorAll("[data-dict-toggle]").forEach((c) =>
    ((c as HTMLInputElement).onchange = async () => {
      await api.setDictionaryEnabled((c as HTMLInputElement).dataset.dictToggle!, (c as HTMLInputElement).checked);
      await refreshDict();
    })
  );
  document.querySelectorAll("[data-dict-del]").forEach((b) =>
    (b as HTMLButtonElement).onclick = async () => {
      await api.deleteDictionaryEntry((b as HTMLButtonElement).dataset.dictDel!);
      await refreshDict();
    }
  );
  document.getElementById("dict-tab-vocab")?.addEventListener("click", () => {
    state.dictTab = "vocab";
    rerenderView();
  });
  document.getElementById("dict-tab-snippet")?.addEventListener("click", () => {
    state.dictTab = "snippet";
    rerenderView();
  });
  document.querySelectorAll("[data-dict-star]").forEach((b) =>
    (b as HTMLButtonElement).onclick = async () => {
      const id = (b as HTMLButtonElement).dataset.dictStar!;
      const cur = state.dict.find((e) => e.id === id);
      const res = await api.starDictionaryEntry(id, !cur?.starred);
      if (res) state.dict = res;
      rerenderView();
    }
  );
}
