// Platform detection — synchronous, reliable in Tauri's embedded WebView.
export const isMac = navigator.platform.startsWith("Mac");
