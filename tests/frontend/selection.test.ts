import assert from "node:assert/strict";
import test from "node:test";

import { addSelected, retainVisible, selectRange, toggleSelected } from "../../src/lib/selection.ts";

test("切换单个邮件选择且不修改旧集合", () => {
  const original = new Set([1]);
  const added = toggleSelected(original, 2);
  assert.deepEqual([...original], [1]);
  assert.deepEqual([...added], [1, 2]);
  assert.deepEqual([...toggleSelected(added, 1)], [2]);
});

test("范围选择包含锚点和目标，颠倒顺序也成立", () => {
  const visible = [10, 11, 12, 13];
  assert.deepEqual(selectRange(visible, 11, 13), [11, 12, 13]);
  assert.deepEqual(selectRange(visible, 13, 11), [11, 12, 13]);
  assert.deepEqual(selectRange(visible, 99, 12), [12]);
});

test("追加范围和保留当前页邮件", () => {
  assert.deepEqual([...addSelected(new Set([1]), [2, 3])], [1, 2, 3]);
  const kept = retainVisible(new Set([1, 2]), [2, 3]);
  assert.deepEqual([...kept], [2]);
  const same = retainVisible(new Set([2]), [1, 2]);
  assert.equal(same.has(2), true);
  assert.equal(same.size, 1);
});
