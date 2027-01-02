import { copyText, downloadModel, pickAudioDevice, togglePlay } from "./actions";
import { navigate, rerenderView } from "./hooks";
import { api } from "./ipc";
import { applyPerms, refreshAudioDevices } from "./loaders";
import { state } from "./store";
import { toast } from "./toast";

/**
 * Cross-view delegated bindings. These elements appear in more than one view
 * (e.g. `[data-copy-hist]` on Home and History; `#mic-test` on Setup and
 * Onboarding; `#goto-models` on Dictate and Home) or replace the page shell,
 * so they stay in one place instead of being duplicated per view.
 */
export function bindGlobal(): void {
  // Model download controls (Models catalog, S1 card, Onboarding).
  document.querySelectorAll("[data-dl]").forEach((b) =>
    (b as HTMLButtonElement).onclick = () => downloadModel((b as HTMLButtonElement).dataset.dl!)
  );
  document.querySelectorAll("[data-cancel-dl]").forEach((b) =>
    (b as HTMLButtonElement).onclick = async () => {
      const id = (b as HTMLButtonElement).dataset.cancelDl!;
      const msg = await api.cancelDownload(id);
      if (msg !== null) toast("Download cancelled", "info");
    }
  );

  // Permission enable buttons (Setup, Onboarding).
  document.querySelectorAll("[data-perm]").forEach((b) => {
    (b as HTMLButtonElement).onclick = async () => {
      const kind = (b as HTMLButtonElement).dataset.perm;
      if (!kind) return;
      const res = await api.requestPermission(kind);
      if (res) applyPerms(res);
      if (state.view === "setup" || state.view === "onboard") rerenderView();
    };
  });

  // Microphone picker + test controls (Setup, Onboarding).
  document.querySelectorAll("[data-pick-mic]").forEach((b) =>
    (b as HTMLButtonElement).onclick = () => pickAudioDevice((b as HTMLButtonElement).dataset.pickMic ?? null)
  );
  (document.getElementById("mic-use-default") as HTMLButtonElement | null)?.addEventListener("click", () => {
    pickAudioDevice(null);
  });
  (document.getElementById("mic-refresh") as HTMLButtonElement | null)?.addEventListener("click", refreshAudioDevices);
  (document.getElementById("mic-open-settings") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    await api.openMicSettings();
  });
  (document.getElementById("mic-test") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    state.micTesting = true;
    state.micTest = null;
    if (state.view === "setup" || state.view === "onboard") rerenderView();
    const res = await api.testMicrophone();
    state.micTesting = false;
    if (res) {
      state.micTest = res;
      if (res.peak <= 0.02) toast("Microphone test heard nothing — check mic + privacy toggle", "error");
      else toast("Microphone test OK", "success");
    }
    if (state.view === "setup" || state.view === "onboard") rerenderView();
  });

  // Navigation shortcuts (Home, Dictate, History).
  (document.getElementById("goto-models") as HTMLButtonElement | null)?.addEventListener("click", () => {
    navigate("models");
  });
  (document.getElementById("goto-history") as HTMLElement | null)?.addEventListener("click", (e) => {
    e.preventDefault();
    navigate("history");
  });
  (document.getElementById("hero-dictate") as HTMLButtonElement | null)?.addEventListener("click", () => {
    navigate("dictate");
  });

  // History-item actions (History list + Home timeline).
  document.querySelectorAll("[data-copy-hist]").forEach((b) =>
    (b as HTMLButtonElement).onclick = () => {
      const h = state.history[Number((b as HTMLButtonElement).dataset.copyHist)];
      if (h) copyText(h.text);
    }
  );
  document.querySelectorAll("[data-play]").forEach((b) =>
    (b as HTMLButtonElement).onclick = () => togglePlay((b as HTMLButtonElement).dataset.play!)
  );
}
