import assert from "node:assert/strict";
import test from "node:test";

import {
  hasBlockingOverlay,
  isEditableTarget,
  resolveListShortcut,
  type ShortcutEvent,
} from "../../src/lib/shortcuts.ts";

const event = (key: string, patch: Partial<ShortcutEvent> = {}): ShortcutEvent => ({
  key,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  shiftKey: false,
  repeat: false,
  isComposing: false,
  ...patch,
});

const open = { blocked: false, editable: false };

test("支持约定快捷键并忽略大小写", () => {
  assert.equal(resolveListShortcut(event("ArrowDown"), open), "down");
  assert.equal(resolveListShortcut(event("ArrowUp"), open), "up");
  assert.equal(resolveListShortcut(event("Delete"), open), "delete");
  assert.equal(resolveListShortcut(event("/"), open), "search");
  assert.equal(resolveListShortcut(event("r"), open), "reply");
  assert.equal(resolveListShortcut(event("A"), open), "reply_all");
  assert.equal(resolveListShortcut(event("F"), open), "forward");
  assert.equal(resolveListShortcut(event("u"), open), "unread");
});

test("弹窗、输入区和组合键下不触发", () => {
  assert.equal(resolveListShortcut(event("r"), { blocked: true, editable: false }), null);
  assert.equal(resolveListShortcut(event("Delete"), { blocked: false, editable: true }), null);
  assert.equal(resolveListShortcut(event("r", { ctrlKey: true }), open), null);
  assert.equal(resolveListShortcut(event("a", { metaKey: true }), open), null);
  assert.equal(resolveListShortcut(event("f", { altKey: true }), open), null);
  assert.equal(resolveListShortcut(event("u", { isComposing: true }), open), null);
});

test("长按只允许连续移动，不能重复触发删除和回复", () => {
  assert.equal(resolveListShortcut(event("ArrowDown", { repeat: true }), open), "down");
  assert.equal(resolveListShortcut(event("Delete", { repeat: true }), open), null);
  assert.equal(resolveListShortcut(event("r", { repeat: true }), open), null);
});

test("输入控件和弹层能被识别为阻塞区域", () => {
  assert.equal(isEditableTarget(null), false);
  assert.equal(isEditableTarget({ closest: () => ({}) }), true);
  assert.equal(isEditableTarget({ closest: () => null }), false);
  assert.equal(hasBlockingOverlay(null), false);
  assert.equal(hasBlockingOverlay({ querySelector: () => ({}) }), true);
  assert.equal(hasBlockingOverlay({ querySelector: () => null }), false);
});
