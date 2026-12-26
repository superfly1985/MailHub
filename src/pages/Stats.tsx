// 统计：收发量、趋势、时段分布、来往最多的人。图表是手画的 SVG，不引第三方图表库。

import { useQueryClient } from "@tanstack/react-query";
import { ArrowLeft } from "lucide-react";
import { useState, type ReactNode } from "react";

import { Avatar } from "../components/Avatar";
import { EmptyState, Spinner } from "../components/ui";
import { api } from "../lib/api";
import { cn } from "../lib/cn";
import { useAccounts, useStats } from "../lib/queries";
import { useUi } from "../lib/store";
import type { DayStat } from "../lib/types";

const RANGES = [7, 30, 90, 365];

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
        <div className="flex rounded-md bg-surface-2 p-0.5">
          {RANGES.map((r) => (
            <button
              key={r}
              type="button"
              onClick={() => setDays(r)}
              className={cn(
                "h-6 rounded px-2.5 text-[0.929rem] transition-colors",
                days === r ? "bg-surface font-medium shadow-sm" : "text-fg-2 hover:text-fg",
              )}
            >
              {r === 365 ? "近一年" : `近 ${r} 天`}
            </button>
          ))}
        </div>
        <select
          value={accountId}
          onChange={(e) => setAccountId(e.target.value)}
          className="h-7 rounded-md border border-line bg-surface px-2 text-[0.929rem] outline-none focus:border-accent"
        >
          <option value="">全部账号</option>
          {(accounts.data ?? []).map((a) => (
            <option key={a.id} value={a.id}>
              {a.label || a.email}
            </option>
          ))}
        </select>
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
              <Kpi label="收到" value={d.received} accent />
              <Kpi label="发出" value={d.sent} />
              <Kpi label="未读（收件箱）" value={d.unread_inbox} />
              <Kpi label="带附件的邮件" value={d.with_attachments} hint={`附件共 ${d.attachment_count} 个`} />
            </div>

            <Card title={`每天收发趋势`} subtitle="深色是收到，浅色是发出">
              <TrendChart days={bucket(d.per_day, days)} />
            </Card>

            <div className="grid grid-cols-2 gap-4">
              <Card title="时段分布" subtitle="几点来信最多">
                <Histogram values={d.by_hour} labels={d.by_hour.map((_, i) => String(i))} highlightEvery={4} />
              </Card>
              <Card title="星期分布" subtitle="按收到的时间算">
                <Histogram values={d.by_weekday} labels={["日", "一", "二", "三", "四", "五", "六"]} />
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

function Kpi({ label, value, hint, accent }: { label: string; value: number; hint?: string; accent?: boolean }) {
  return (
    <div className="rounded-lg border border-line bg-surface p-4">
      <div className="text-[0.929rem] text-fg-2">{label}</div>
      <div className={cn("mt-1 text-2xl font-semibold tabular-nums", accent ? "text-accent" : "text-fg")}>{value.toLocaleString()}</div>
      {hint && <div className="mt-0.5 text-xs text-fg-3">{hint}</div>}
    </div>
  );
}

function Card({ title, subtitle, children }: { title: string; subtitle?: string; children: ReactNode }) {
  return (
    <div className="rounded-lg border border-line bg-surface p-4">
      <div className="mb-3 flex items-baseline gap-2">
        <span className="text-sm font-semibold">{title}</span>
        {subtitle && <span className="text-xs text-fg-3">{subtitle}</span>}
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

const ACCENT = "var(--accent)";
const ACCENT_SOFT = "color-mix(in srgb, var(--accent) 35%, transparent)";

function TrendChart({ days }: { days: { label: string; received: number; sent: number }[] }) {
  const W = 900;
  const H = 180;
  const padX = 8;
  const padTop = 14;
  const max = Math.max(1, ...days.map((d) => Math.max(d.received, d.sent)));
  const step = (W - padX * 2) / Math.max(1, days.length);
  const bar = Math.max(2, Math.min(14, step * 0.35));
  const y = (v: number) => H - (v / max) * (H - padTop);
  const labelEvery = Math.ceil(days.length / 10);

  return (
    <svg viewBox={`0 0 ${W} ${H + 18}`} className="w-full" role="img" aria-label="每天收发趋势">
      {[0.25, 0.5, 0.75, 1].map((t) => (
        <line key={t} x1={padX} x2={W - padX} y1={y(max * t)} y2={y(max * t)} stroke="var(--line)" strokeDasharray="3 4" />
      ))}
      {days.map((d, i) => {
        const cx = padX + step * i + step / 2;
        return (
          <g key={i}>
            <rect x={cx - bar - 1} y={y(d.received)} width={bar} height={H - y(d.received)} fill={ACCENT} rx={1.5}>
              <title>{d.label} 收到 {d.received}</title>
            </rect>
            <rect x={cx + 1} y={y(d.sent)} width={bar} height={H - y(d.sent)} fill={ACCENT_SOFT} rx={1.5}>
              <title>{d.label} 发出 {d.sent}</title>
            </rect>
            {i % labelEvery === 0 && (
              <text x={cx} y={H + 14} textAnchor="middle" fontSize="11" fill="var(--fg-3)">
                {d.label}
              </text>
            )}
          </g>
        );
      })}
    </svg>
  );
}

function Histogram({ values, labels, highlightEvery = 0 }: { values: number[]; labels: string[]; highlightEvery?: number }) {
  const max = Math.max(1, ...values);
  return (
    <div className="flex h-36 items-end gap-1">
      {values.map((v, i) => (
        <div key={i} className="flex h-full flex-1 flex-col items-center justify-end gap-1" title={`${labels[i]}：${v} 封`}>
          <div
            className={cn("w-full rounded-t-sm transition-all", v > 0 ? "bg-accent" : "bg-surface-2")}
            style={{ height: `${(v / max) * 100}%`, minHeight: 2, opacity: highlightEvery && i % highlightEvery !== 0 ? 0.75 : 1 }}
          />
          <span className={cn("text-[0.714rem]", highlightEvery && i % highlightEvery !== 0 ? "invisible" : "text-fg-3")}>{labels[i]}</span>
        </div>
      ))}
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
      <button type="button" onClick={() => void open()} className="group flex w-full items-center gap-3 px-1 py-2 text-left transition-colors hover:bg-surface-2/60">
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
        <ArrowLeft className="h-4 w-4 shrink-0 -rotate-180 text-fg-3 opacity-0 transition-opacity group-hover:opacity-100" />
      </button>
    </li>
  );
}
