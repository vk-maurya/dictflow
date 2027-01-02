import { fmtClock } from "./format";
import { state } from "./store";

export function startTimer(): void {
  if (state.recordTick != null) return;
  if (state.recordStartedAt == null) state.recordStartedAt = Date.now();
  state.recordTick = window.setInterval(paintRecTimer, 250);
  paintRecTimer();
}

export function stopTimer(): void {
  if (state.recordTick != null) {
    window.clearInterval(state.recordTick);
    state.recordTick = null;
  }
  state.recordStartedAt = null;
  paintRecTimer();
}

export function paintRecTimer(): void {
  const el = document.getElementById("rec-timer");
  if (!el) return;
  if (!state.recordStartedAt) {
    el.textContent = "";
    el.hidden = true;
    return;
  }
  el.hidden = false;
  el.textContent = fmtClock((Date.now() - state.recordStartedAt) / 1000);
}
