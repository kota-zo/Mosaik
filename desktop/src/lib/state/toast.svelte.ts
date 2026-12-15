// Short messages at the bottom of the window ("Copied", an error).

export interface Toast {
  id: number;
  text: string;
  kind: "info" | "error";
}

let next = 1;
export const toasts = $state<{ list: Toast[] }>({ list: [] });

export function toast(text: string, kind: "info" | "error" = "info", duration = kind === "error" ? 5000 : 2200) {
  const id = next++;
  toasts.list = [...toasts.list, { id, text, kind }];
  setTimeout(() => (toasts.list = toasts.list.filter((x) => x.id !== id)), duration);
}
