// 邮件列表的多选规则。界面只保存 id 集合，范围选择按当前加载顺序计算。

export function toggleSelected(selected: ReadonlySet<number>, id: number): Set<number> {
  const next = new Set(selected);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  return next;
}

export function selectRange(visibleIds: readonly number[], anchorId: number, targetId: number): number[] {
  const start = visibleIds.indexOf(anchorId);
  const end = visibleIds.indexOf(targetId);
  if (start < 0 || end < 0) return [targetId];
  const from = Math.min(start, end);
  const to = Math.max(start, end);
  return visibleIds.slice(from, to + 1);
}

export function addSelected(selected: ReadonlySet<number>, ids: readonly number[]): Set<number> {
  const next = new Set(selected);
  for (const id of ids) next.add(id);
  return next;
}

export function retainVisible(selected: ReadonlySet<number>, visibleIds: readonly number[]): Set<number> {
  const visible = new Set(visibleIds);
  let changed = false;
  const next = new Set<number>();
  for (const id of selected) {
    if (visible.has(id)) next.add(id);
    else changed = true;
  }
  return changed ? next : (selected as Set<number>);
}
