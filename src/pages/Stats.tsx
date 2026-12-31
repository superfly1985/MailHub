// 统计：收发量、趋势、时段分布、来往最多的人。图表是手画的 SVG，不引第三方图表库。

import { useQueryClient } from "@tanstack/react-query";
import { ArrowLeft } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { Avatar } from "../components/Avatar";
import { Segmented, SettingsSelect } from "../components/settings-ui";
import { EmptyState, Spinner } from "../components/ui";
import { api } from "../lib/api";
import { cn } from "../lib/cn";
import { useAccounts, useStats } from "../lib/queries";
import { useUi } from "../lib/store";
import type { DayStat } from "../lib/types";

const RANGES = [7, 30, 90, 365];
const RANGE_OPTIONS = RANGES.map((r) => ({ value: String(r), label: r === 365 ? "近一年" : `近 ${r} 天` }));

const ACCENT = "var(--accent)";
const ACCENT_SOFT = "color-mix(in srgb, var(--accent) 35%, transparent)";

export function Stats() {
  const accounts = useAccounts();
  const [days, setDays] = useState(30);
  const [accountId, setAccountId] = useState("");
  const stats = useStats(days, accountId || undefined);
  const d = stats.data;

  return (
    // min-h-0 不能省：缺了它 section 会被内容撑开，统计区失去溢出、滚轮滚不动
    <section className="flex min-h-0 min-w-0 flex-1 flex-col bg-surface">
      <div className="flex h-12 shrink-0 items-center gap-3 border-b border-line px-4">
        <h1 className="text-[1.071rem] font-semibold">统计</h1>
        <Segmented label="统计范围" value={String(days)} options={RANGE_OPTIONS} onChange={(v) => setDays(Number(v))} />
        <SettingsSelect
          aria-label="统计账号"
          value={accountId}
          onChange={(e) => setAccountId(e.target.value)}
          className="w-36 shrink-0"
        >
          <option value="">全部账号</option>
          {(accounts.data ?? []).map((a) => (
            <option key={a.id} value={a.id}>
              {a.label || a.email}
            </option>
          ))}
        </SettingsSelect>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto p-6">
        {stats.isPending ? (
          <div className="flex h-full items-center justify-center text-fg-3">
            <Spinner className="h-5 w-5" />
          </div>
        ) : !d ? (
          <EmptyState title="还没有可统计的邮件" />
        ) : (
          <div className="mx-auto max-w-5xl space-y-5">
            <div className="grid grid-cols-4 gap-4">
              <Kpi label="收到" value={d.received} />
              <Kpi label="发出" value={d.sent} />
              <Kpi label="未读（收件箱）" value={d.unread_inbox} />
              <Kpi label="带附件的邮件" value={d.with_attachments} hint={`附件共 ${d.attachment_count} 个`} />
            </div>

            <Card title="每天收发趋势" subtitle={<TrendLegend />}>
              <TrendChart days={bucket(d.per_day, days)} />
            </Card>

            <div className="grid grid-cols-2 gap-4">
              <Card title="时段分布" subtitle="几点来信最多">
                <Histogram values={d.by_hour} labels={d.by_hour.map((_, i) => String(i))} unit="点" highlightEvery={4} caption="时段分布" />
              </Card>
              <Card title="星期分布" subtitle="按收到的时间算">
                <Histogram values={d.by_weekday} labels={["日", "一", "二", "三", "四", "五", "六"]} caption="星期分布" />
              </Card>
            </div>

            <Card title="来往最多" subtitle="点一位直接看和他的邮件">
              {d.top_senders.length === 0 ? (
                <div className="py-6 text-center text-[0.929rem] text-fg-3">还没有数据</div>
              ) : (
                <ol className="divide-y divide-line/60">
                  {d.top_senders.map((s, i) => (
                    <SenderRow key={s.email} rank={i + 1} sender={s} max={d.top_senders[0].count} />
                  ))}
                </ol>
              )}
            </Card>
          </div>
        )}
      </div>
    </section>
  );
}

function TrendLegend() {
  return (
    <span className="inline-flex flex-wrap items-center gap-x-3 gap-y-1 text-[0.857rem] text-fg-2">
      <span className="inline-flex items-center gap-1.5">
        <span aria-hidden className="h-2.5 w-2.5 rounded-sm" style={{ background: ACCENT }} />
        收到
      </span>
      <span className="inline-flex items-center gap-1.5">
        <span aria-hidden className="h-2.5 w-2.5 rounded-sm" style={{ background: ACCENT_SOFT }} />
        发出
      </span>
    </span>
  );
}

function Kpi({ label, value, hint }: { label: string; value: number; hint?: string }) {
  return (
    <div className="rounded-[0.929rem] border border-line bg-panel p-4 shadow-[0_1px_2px_rgba(15,23,42,0.04)] dark:shadow-[0_1px_2px_rgba(0,0,0,0.18)]">
      <div className="text-[0.929rem] text-fg-2">{label}</div>
      <div className="mt-1 text-2xl font-semibold tabular-nums text-fg">{value.toLocaleString()}</div>
      {hint && <div className="mt-0.5 text-xs text-fg-2">{hint}</div>}
    </div>
  );
}

function Card({ title, subtitle, children }: { title: string; subtitle?: ReactNode; children: ReactNode }) {
  return (
    <div className="rounded-[0.929rem] border border-line bg-panel p-4 shadow-[0_1px_2px_rgba(15,23,42,0.04)] dark:shadow-[0_1px_2px_rgba(0,0,0,0.18)]">
      <div className="mb-3 flex flex-wrap items-baseline gap-x-2 gap-y-1">
        <span className="text-[0.964rem] font-semibold text-fg">{title}</span>
        {subtitle && <span className="text-[0.857rem] leading-[1.55] text-fg-2">{subtitle}</span>}
      </div>
      {children}
    </div>
  );
}

/** 天数多的时候按周 / 月合并，不然柱子太密 */
function bucket(days: DayStat[], range: number): { label: string; received: number; sent: number }[] {
  if (range <= 31) return days.map((d) => ({ label: d.date.slice(5).replace("-", "/"), received: d.received, sent: d.sent }));
  const size = range <= 100 ? 7 : 30;
  const out: { label: string; received: number; sent: number }[] = [];
  for (let i = 0; i < days.length; i += size) {
    const slice = days.slice(i, i + size);
    out.push({
      label: slice[0].date.slice(5).replace("-", "/"),
      received: slice.reduce((n, d) => n + d.received, 0),
      sent: slice.reduce((n, d) => n + d.sent, 0),
    });
  }
  return out;
}

/** 刻度步长取 1/2/5×10ⁿ，并保证计数图的刻度至少是整数 */
function niceStep(rawMax: number, targetTicks = 4): number {
  const rough = Math.max(1, rawMax) / Math.max(1, targetTicks);
  const mag = Math.pow(10, Math.floor(Math.log10(Math.max(1, rough))));
  const norm = rough / mag;
  const nice = norm <= 1 ? 1 : norm <= 2 ? 2 : norm <= 5 ? 5 : 10;
  return Math.max(1, nice * mag);
}

/** SVG 按实际像素宽度画，文字不随容器缩放变小 */
function useElementWidth(fallback: number) {
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(fallback);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const apply = () => setWidth(Math.max(280, Math.round(el.clientWidth)));
    apply();
    const ro = new ResizeObserver(apply);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, width] as const;
}

function TrendChart({ days }: { days: { label: string; received: number; sent: number }[] }) {
  const [wrapRef, W] = useElementWidth(900);
  const H = 196;
  const padTop = 12;
  const padBottom = 26;
  const padLeft = 34;
  const padRight = 8;
  const plotW = Math.max(10, W - padLeft - padRight);
  const plotH = H - padTop - padBottom;
  const rawMax = Math.max(1, ...days.map((d) => Math.max(d.received, d.sent)));
  const tickStep = niceStep(rawMax, 4);
  const max = Math.ceil(rawMax / tickStep) * tickStep;
  const ticks = Array.from({ length: Math.round(max / tickStep) + 1 }, (_, i) => i * tickStep);
  const y = (v: number) => padTop + plotH - (v / max) * plotH;
  const baseY = y(0);
  const step = plotW / Math.max(1, days.length);
  const bar = Math.max(2, Math.min(14, step * 0.34));
  const maxLabels = Math.max(4, Math.floor(plotW / 64));
  const labelEvery = Math.ceil(days.length / maxLabels);
  const totalReceived = days.reduce((n, d) => n + d.received, 0);
  const totalSent = days.reduce((n, d) => n + d.sent, 0);

  return (
    <div ref={wrapRef} className="w-full">
      <svg
        width={W}
        height={H}
        viewBox={`0 0 ${W} ${H}`}
        role="img"
        aria-label={`每天收发趋势：共收到 ${totalReceived} 封，发出 ${totalSent} 封`}
      >
        {ticks.map((t) => (
          <g key={t}>
            <line
              x1={padLeft}
              x2={W - padRight}
              y1={y(t)}
              y2={y(t)}
              stroke="var(--line)"
              strokeDasharray={t === 0 ? undefined : "3 4"}
            />
            <text x={padLeft - 6} y={y(t) + 3.5} textAnchor="end" fontSize="11" fill="var(--fg-3)">
              {t}
            </text>
          </g>
        ))}
        {days.map((d, i) => {
          const cx = padLeft + step * i + step / 2;
          return (
            <g key={i}>
              <rect x={cx - bar - 1} y={y(d.received)} width={bar} height={Math.max(0, baseY - y(d.received))} fill={ACCENT} rx={1.5}>
                <title>{d.label} 收到 {d.received}</title>
              </rect>
              <rect x={cx + 1} y={y(d.sent)} width={bar} height={Math.max(0, baseY - y(d.sent))} fill={ACCENT_SOFT} rx={1.5}>
                <title>{d.label} 发出 {d.sent}</title>
              </rect>
              {i % labelEvery === 0 && (
                <text x={cx} y={H - 7} textAnchor="middle" fontSize="11" fill="var(--fg-3)">
                  {d.label}
                </text>
              )}
            </g>
          );
        })}
      </svg>
      <table className="sr-only">
        <caption>每天收发趋势明细</caption>
        <thead>
          <tr>
            <th>日期</th>
            <th>收到</th>
            <th>发出</th>
          </tr>
        </thead>
        <tbody>
          {days.map((d, i) => (
            <tr key={i}>
              <td>{d.label}</td>
              <td>{d.received}</td>
              <td>{d.sent}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Histogram({
  values,
  labels,
  unit = "",
  highlightEvery = 0,
  caption,
}: {
  values: number[];
  labels: string[];
  unit?: string;
  highlightEvery?: number;
  caption: string;
}) {
  const max = Math.max(1, ...values);
  const total = values.reduce((n, v) => n + v, 0);
  const shown = (i: number) => !highlightEvery || i % highlightEvery === 0;
  return (
    <div>
      <div className="flex h-36 items-end gap-1" role="img" aria-label={`${caption}：共 ${total} 封，最高 ${Math.max(...values, 0)} 封`}>
        {values.map((v, i) => (
          <div key={i} className="flex h-full flex-1 flex-col items-center justify-end gap-1" title={`${labels[i]}${unit}：${v} 封`}>
            <div
              className={cn("w-full rounded-t-sm transition-all", v > 0 ? "bg-accent" : "bg-surface-2")}
              style={{ height: `${(v / max) * 100}%`, minHeight: 2, opacity: highlightEvery && i % highlightEvery !== 0 ? 0.75 : 1 }}
            />
            <span className="h-[0.857rem] whitespace-nowrap text-[0.714rem] leading-[0.857rem] text-fg-3">
              {shown(i) ? `${labels[i]}${unit}` : "\u00A0"}
            </span>
          </div>
        ))}
      </div>
      <table className="sr-only">
        <caption>{caption}明细</caption>
        <thead>
          <tr>
            <th>项目</th>
            <th>邮件数</th>
          </tr>
        </thead>
        <tbody>
          {values.map((v, i) => (
            <tr key={i}>
              <td>{`${labels[i]}${unit}`}</td>
              <td>{v}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function SenderRow({ rank, sender, max }: { rank: number; sender: { name: string; email: string; count: number; unread: number }; max: number }) {
  const qc = useQueryClient();
  const setSelection = useUi((s) => s.setSelection);
  const setQuery = useUi((s) => s.setQuery);
  const setPage = useUi((s) => s.setPage);

  const open = async () => {
    // 先让列表缓存里有东西，切过去不会闪一下空白。
    // 键要和 useMessages 生成的完全一致，差一个字段就等于没预取
    await qc.prefetchQuery({
      queryKey: [
        "messages",
        {
          query: `from:${sender.email}`,
          unread_only: false,
          attachments_only: false,
          starred_only: false,
          limit: 200,
          offset: 0,
          account_id: null,
          folder_id: null,
          role: "inbox",
        },
      ],
      queryFn: () =>
        api.messages({
          query: `from:${sender.email}`,
          unread_only: false,
          attachments_only: false,
          starred_only: false,
          limit: 200,
          offset: 0,
          role: "inbox",
        }),
    });
    setPage("mail");
    setSelection({ scope: "all", role: "inbox", title: `来自 ${sender.name || sender.email}` });
    setQuery(`from:${sender.email}`);
  };

  return (
    <li>
      <button
        type="button"
        onClick={() => void open()}
        className="group flex w-full items-center gap-3 rounded-md px-1 py-2 text-left transition-colors hover:bg-surface-2/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/45"
      >
        <span className="w-5 shrink-0 text-center text-xs tabular-nums text-fg-3">{rank}</span>
        <Avatar name={sender.name} email={sender.email} size={30} />
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm">
            {sender.name || sender.email}
            {sender.name && <span className="ml-2 text-xs text-fg-3">{sender.email}</span>}
          </div>
          <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-surface-2">
            <div className="h-full rounded-full bg-accent" style={{ width: `${(sender.count / max) * 100}%` }} />
          </div>
        </div>
        <span className="shrink-0 text-sm tabular-nums text-fg-2">{sender.count}</span>
        {sender.unread > 0 && <span className="shrink-0 rounded-full bg-danger px-1.5 text-[0.786rem] font-medium leading-4 text-white">{sender.unread} 未读</span>}
        <ArrowLeft className="h-4 w-4 shrink-0 -rotate-180 text-fg-3 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" />
      </button>
    </li>
  );
}
