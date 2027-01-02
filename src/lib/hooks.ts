import type { View } from "../types";
import { state } from "./store";

/**
 * Late-bound render callbacks supplied by main.ts at startup. Lets lib
 * modules (loaders, actions) and view bind handlers trigger a re-render
 * without importing main.ts (no circular imports between lib and views).
 */
export const hooks = {
  render: (): void => {},
  renderView: (): void => {},
  renderHistoryList: (): void => {},
};

/** Re-render the whole shell (sidebar + current view). */
export function rerender(): void {
  hooks.render();
}

/** Re-render only the current view's content. */
export function rerenderView(): void {
  hooks.renderView();
}

/** Switch to a view and re-render the whole shell. */
export function navigate(v: View): void {
  state.view = v;
  hooks.render();
}
