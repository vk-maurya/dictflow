import type { AppStatus, Phase } from "../types";

export type { Phase };

/**
 * Single source of truth for the pill/dashboard phase, derived from the
 * backend status. Priority: recording > transcribing > refining > idle.
 * Shared by the main window (`refreshStatus`) and the overlay (`applyStatus`).
 */
export function derivePhase(s: AppStatus): Phase {
  if (s.recording) return "recording";
  if (s.transcribing) return "transcribing";
  if (s.refining) return "refining";
  return "idle";
}
