// Structured reply of the `toggle_recording` command. Mirrors
// `DictationReply` / `DictationOutcome` in `src-tauri/src/dictation.rs`.
//
// `outcome` is the contract: the dashboard switches on it and never parses the
// human-readable `message` (which is content-free and may be reworded).

export type DictationOutcome =
  | "recording"
  | "pasted"
  | "transcribed"
  | "paste_failed"
  | "nothing_to_paste";

export interface DictationReply {
  outcome: DictationOutcome;
  message: string;
}

export interface ToggleDisplay {
  /** Text for the Dictate view's "Last result" card. */
  lastResult: string;
  /** Error message to toast when the user must know the paste did not land. */
  errorToast: string | null;
}

/**
 * Decide what the dashboard shows after `toggle_recording` replies.
 *
 * A finished dictation (`pasted` / `transcribed`) returns a content-free status
 * line, so the transcript is read from history instead. A paste failure keeps
 * the transcript in history but must show the failure message rather than
 * masquerading as a pasted result.
 */
export function describeToggleReply(
  reply: DictationReply,
  latestTranscript: string | undefined,
): ToggleDisplay {
  switch (reply.outcome) {
    case "pasted":
    case "transcribed":
      return { lastResult: latestTranscript ?? reply.message, errorToast: null };
    case "paste_failed":
      return { lastResult: reply.message, errorToast: reply.message };
    case "recording":
    case "nothing_to_paste":
    default:
      return { lastResult: reply.message, errorToast: null };
  }
}
