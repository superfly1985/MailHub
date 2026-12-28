// 邮件列表快捷键解析。焦点在输入控件或弹层里时不响应，避免误触删除和回复。

export type ListShortcut =
  | "down"
  | "up"
  | "delete"
  | "reply"
  | "reply_all"
  | "forward"
  | "unread"
  | "search";

export interface ShortcutEvent {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  repeat: boolean;
  isComposing?: boolean;
}

export function isEditableTarget(target: EventTarget | null): boolean {
  const el = target as { closest?: (selector: string) => unknown } | null;
  if (!el || typeof el.closest !== "function") return false;
  return !!el.closest(
    "input, textarea, select, [contenteditable='true'], [contenteditable=''], [role='textbox'], [role='combobox']",
  );
}

export function hasBlockingOverlay(doc: Pick<Document, "querySelector"> | null): boolean {
  return !!doc?.querySelector(
    '[role="dialog"], [role="menu"], dialog[open], [aria-modal="true"], [data-shortcut-guard]',
  );
}

export function resolveListShortcut(
  e: ShortcutEvent,
  context: { blocked: boolean; editable: boolean },
): ListShortcut | null {
  if (context.blocked || context.editable || e.isComposing) return null;
  if (e.ctrlKey || e.metaKey || e.altKey) return null;

  const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;
  const action = (() => {
    switch (key) {
      case "ArrowDown":
        return "down";
      case "ArrowUp":
        return "up";
      case "Delete":
        return "delete";
      case "/":
        return "search";
      case "r":
        return "reply";
      case "a":
        return "reply_all";
      case "f":
        return "forward";
      case "u":
        return "unread";
      default:
        return null;
    }
  })();

  if (!action) return null;
  if (e.repeat && action !== "down" && action !== "up") return null;
  return action;
}
