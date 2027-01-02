export function toast(msg: string, kind: "info" | "success" | "error" = "info", actionLabel?: string, actionFn?: () => void): void {
  const box = document.getElementById("toasts")!;
  const el = document.createElement("div");
  el.className = `toast ${kind}`;
  el.textContent = msg;
  if (actionLabel && actionFn) {
    const btn = document.createElement("button");
    btn.className = "toast-action";
    btn.textContent = actionLabel;
    btn.addEventListener("click", () => { actionFn(); el.remove(); });
    el.appendChild(btn);
  }
  box.appendChild(el);
  setTimeout(() => el.remove(), kind === "error" ? 10000 : 4000);
}
