// 联系人标签的预置建议。只出现在下拉里不占存储，用户输入别的名字就自动成为自定义标签。

export const PRESET_TAGS = ["同事", "客户", "供应商", "家人", "朋友", "订阅"] as const;

/** 预置在前、已用在后，去重；给编辑框的 datalist 用 */
export function tagOptions(used: string[]): string[] {
  const seen = new Set(used.map((t) => t.trim()).filter(Boolean));
  return [...PRESET_TAGS.filter((t) => !seen.has(t)), ...used.filter((t) => t.trim())];
}

/**
 * 标签配色：明暗两套都配好的柔色对。同一个标签永远同色（名字哈希取色），
 * 一眼区分不同标签；没有特意"指定"颜色的入口，改名字就换色，够用。
 */
const TAG_COLORS = [
  "bg-amber-100 text-amber-800 dark:bg-amber-400/15 dark:text-amber-300",
  "bg-sky-100 text-sky-800 dark:bg-sky-400/15 dark:text-sky-300",
  "bg-emerald-100 text-emerald-800 dark:bg-emerald-400/15 dark:text-emerald-300",
  "bg-rose-100 text-rose-800 dark:bg-rose-400/15 dark:text-rose-300",
  "bg-violet-100 text-violet-800 dark:bg-violet-400/15 dark:text-violet-300",
  "bg-cyan-100 text-cyan-800 dark:bg-cyan-400/15 dark:text-cyan-300",
  "bg-orange-100 text-orange-800 dark:bg-orange-400/15 dark:text-orange-300",
  "bg-fuchsia-100 text-fuchsia-800 dark:bg-fuchsia-400/15 dark:text-fuchsia-300",
];

/** 浅一档的标签底色：筛选片未选中态用，选中/未选中靠深浅区分（2026-12-28 用户定的规则） */
const TAG_COLORS_SOFT = [
  "bg-amber-500/5 text-amber-600/70 dark:bg-amber-400/[0.035] dark:text-amber-200/50",
  "bg-sky-500/5 text-sky-600/70 dark:bg-sky-400/[0.035] dark:text-sky-200/50",
  "bg-emerald-500/5 text-emerald-600/70 dark:bg-emerald-400/[0.035] dark:text-emerald-200/50",
  "bg-rose-500/5 text-rose-600/70 dark:bg-rose-400/[0.035] dark:text-rose-200/50",
  "bg-violet-500/5 text-violet-600/70 dark:bg-violet-400/[0.035] dark:text-violet-200/50",
  "bg-cyan-500/5 text-cyan-600/70 dark:bg-cyan-400/[0.035] dark:text-cyan-200/50",
  "bg-orange-500/5 text-orange-600/70 dark:bg-orange-400/[0.035] dark:text-orange-200/50",
  "bg-fuchsia-500/5 text-fuchsia-600/70 dark:bg-fuchsia-400/[0.035] dark:text-fuchsia-200/50",
];

/** 和 tagColor 同哈希同顺序的浅色版 */
export function tagColorSoft(tag: string): string {
  const t = tag.trim();
  if (!t) return "bg-surface text-fg-3";
  let h = 0;
  for (let i = 0; i < t.length; i++) h = (h * 31 + t.charCodeAt(i)) | 0;
  return TAG_COLORS_SOFT[Math.abs(h) % TAG_COLORS_SOFT.length];
}

export function tagColor(tag: string): string {
  const t = tag.trim();
  if (!t) return "bg-surface-2 text-fg-3";
  let h = 0;
  for (let i = 0; i < t.length; i++) h = (h * 31 + t.charCodeAt(i)) | 0;
  return TAG_COLORS[Math.abs(h) % TAG_COLORS.length];
}

/** 实色小圆点：和 tagColor 同哈希同顺序，8px 的点用浅色底几乎看不见，得用饱和色 */
const DOT_COLORS = [
  "bg-amber-500",
  "bg-sky-500",
  "bg-emerald-500",
  "bg-rose-500",
  "bg-violet-500",
  "bg-cyan-500",
  "bg-orange-500",
  "bg-fuchsia-500",
];

export function tagDot(tag: string): string {
  const t = tag.trim();
  if (!t) return "bg-fg-3";
  let h = 0;
  for (let i = 0; i < t.length; i++) h = (h * 31 + t.charCodeAt(i)) | 0;
  return DOT_COLORS[Math.abs(h) % DOT_COLORS.length];
}

