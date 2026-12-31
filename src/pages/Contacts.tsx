// 通讯录：搜索、标签、增删改，和外部通讯录（global-mail 的 contacts.json）双向同步；
// 邮件组（群发用的收件人集合）也在这里管理。

import { useQueryClient } from "@tanstack/react-query";
import { ask } from "@tauri-apps/plugin-dialog";
import { ArrowDownToLine, ArrowUpFromLine, Check, MoreHorizontal, Pencil, PenLine, Plus, Power, Search, Trash, Users, X } from "lucide-react";
import { useEffect, useId, useRef, useState, type CSSProperties, type ReactNode } from "react";

import { Avatar } from "../components/Avatar";
import { ContextMenu } from "../components/ContextMenu";
import { SettingsDialog, SettingsField, SettingsIconButton, SettingsInput } from "../components/settings-ui";
import { Button, EmptyState, IconButton, Spinner } from "../components/ui";
import { api } from "../lib/api";
import { cn } from "../lib/cn";
import { fmtRelative } from "../lib/format";
import {
  useContactCounts,
  useContactGroups,
  useContacts,
  useDebounced,
  useDeleteContact,
  useDeleteGroup,
  useGroups,
  useSaveContact,
  useSaveGroup,
  useSetContactEnabled,
} from "../lib/queries";
import { tagColor, tagColorSoft, tagDot, tagOptions } from "../lib/tags";
import { toastError, useUi } from "../lib/store";
import type { Contact, GroupMember, MailGroup, MailGroupInput } from "../lib/types";

const SOURCES = [
  { key: "", label: "全部" },
  { key: "manual", label: "手工添加" },
  { key: "import", label: "导入" },
  { key: "auto", label: "自动收集" },
];

const SOURCE_LABEL: Record<string, string> = { manual: "手工", import: "导入", auto: "自动" };

type View = "contacts" | "groups";

export function Contacts() {
  const qc = useQueryClient();
  const pushToast = useUi((s) => s.pushToast);
  const openCompose = useUi((s) => s.openCompose);
  const deleteContact = useDeleteContact();
  const setEnabled = useSetContactEnabled();
  const [view, setView] = useState<View>("contacts");
  const [search, setSearch] = useState("");
  const q = useDebounced(search.trim(), 200);
  const [source, setSource] = useState("");
  // 标签筛选：纯前端过滤，通讯录规模不需要动接口
  const [tag, setTag] = useState("");
  const [editing, setEditing] = useState<Contact | "new" | null>(null);
  const [rowMenu, setRowMenu] = useState<{ x: number; y: number; c: Contact } | null>(null);
  const [busy, setBusy] = useState(false);

  const list = useContacts(q, source);
  const counts = useContactCounts();
  const items = list.data ?? [];
  const shown = tag ? items.filter((c) => c.group === tag) : items;
  const groupsList = useContactGroups();
  const usedTags = [...(groupsList.data ?? [])].sort((a, b) => a.localeCompare(b, "zh"));
  const saveContact = useSaveContact();
  // 行内直接改标签：只动 group，其它字段原样带回（后端按 id 就地更新、来源不变）
  const applyTag = (c: Contact, t: string) =>
    saveContact.mutate({ id: c.id, name: c.name, email: c.email, group: t, note: c.note });

  const runImport = async () => {
    setBusy(true);
    try {
      const r = await api.importContacts();
      await qc.invalidateQueries({ queryKey: ["contacts"] });
      pushToast({ kind: "success", text: `从外部通讯录导入 ${r.imported} 条`, detail: `${r.path}（文件里共 ${r.total} 条联系人）` });
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  const runExport = async () => {
    setBusy(true);
    try {
      const r = await api.exportContacts();
      pushToast({ kind: "success", text: `已把 ${r.exported} 条联系人合并进外部通讯录`, detail: `${r.path}（现在共 ${r.total} 条）` });
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  const remove = async (c: Contact) => {
    const yes = await ask(`删除联系人 ${c.name || c.email}？`, { title: "删除联系人", okLabel: "删除", cancelLabel: "取消" });
    if (!yes) return;
    deleteContact.mutate(c.id, { onSuccess: () => pushToast({ kind: "info", text: "已删除联系人" }) });
  };

  return (
    // min-h-0 不能省：缺了它 section 会被内容撑开，联系人列表失去溢出、滚轮滚不动
    <section className="@container flex min-h-0 min-w-0 flex-1 flex-col bg-surface">
      <div className="flex h-12 shrink-0 items-center gap-3 border-b border-line px-4">
        <h1 className="text-[1.071rem] font-semibold">通讯录</h1>
        <div className="flex rounded-md bg-surface-2 p-0.5">
          {(
            [
              { key: "contacts", label: "联系人" },
              { key: "groups", label: "邮件组" },
            ] as const
          ).map((v) => (
            <button
              key={v.key}
              type="button"
              onClick={() => setView(v.key)}
              className={cn(
                "h-6 rounded px-2.5 text-[0.929rem] transition-colors",
                view === v.key ? "bg-surface font-medium shadow-sm" : "text-fg-2 hover:text-fg",
              )}
            >
              {v.label}
            </button>
          ))}
        </div>
        {view === "contacts" && counts.data && (
          <span className="text-xs text-fg-3">
            共 {counts.data.total} 位，其中 {counts.data.auto} 位来自邮件往来
          </span>
        )}
      </div>

      {view === "contacts" ? (
        <>
          <div className="flex h-11 shrink-0 items-center gap-2 border-b border-line px-3">
            <div className="flex h-7 min-w-0 max-w-sm flex-1 items-center gap-2 rounded-md bg-surface-2 px-2.5 focus-within:ring-2 focus-within:ring-accent/30">
              <Search className="h-3.5 w-3.5 shrink-0 text-fg-3" />
              <input
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder="搜索姓名、邮箱、备注"
                spellCheck={false}
                className="min-w-0 flex-1 bg-transparent text-[0.929rem] outline-none placeholder:text-fg-3"
              />
            </div>
            <div className="flex shrink-0 rounded-md bg-surface-2 p-0.5">
              {SOURCES.map((s) => (
                <button
                  key={s.key}
                  type="button"
                  onClick={() => setSource(s.key)}
                  className={cn(
                    "h-6 rounded px-2.5 text-[0.929rem] transition-colors",
                    source === s.key ? "bg-surface font-medium shadow-sm" : "text-fg-2 hover:text-fg",
                  )}
                >
                  {s.label}
                </button>
              ))}
            </div>
            <Button size="sm" onClick={() => void runImport()} disabled={busy} title="从外部通讯录（global-mail 的 contacts.json）导入">
              <ArrowDownToLine className="h-3.5 w-3.5" />
              导入
            </Button>
            <Button size="sm" onClick={() => void runExport()} disabled={busy} title="把本地联系人合并进外部通讯录">
              <ArrowUpFromLine className="h-3.5 w-3.5" />
              导出
            </Button>
            <Button size="sm" variant="primary" onClick={() => setEditing("new")}>
              <Plus className="h-3.5 w-3.5" />
              添加
            </Button>
          </div>

          {usedTags.length > 0 && (
            <div className="flex h-9 shrink-0 items-center gap-1.5 overflow-x-auto border-b border-line px-3">
              <span className="shrink-0 text-xs text-fg-3">标签</span>
              {[{ key: "", label: "全部" }, ...usedTags.map((t) => ({ key: t, label: t }))].map((t) => (
                <button
                  key={t.key}
                  type="button"
                  onClick={() => setTag(t.key)}
                  className={cn(
                    // 按钮本身就是标签色：未选中浅一档、选中深一档，靠深浅区分，不靠色点
                    "inline-flex h-7 shrink-0 items-center whitespace-nowrap rounded-md border border-line px-2.5 text-[0.929rem] font-medium transition-colors hover:brightness-[0.97] dark:hover:brightness-110",
                    tag === t.key
                      ? t.key
                        ? tagColor(t.key)
                        : "bg-accent-soft text-accent-fg"
                      : t.key
                        ? tagColorSoft(t.key)
                        : "bg-surface text-fg-2 hover:bg-surface-2",
                  )}
                >
                  {t.label}
                </button>
              ))}
            </div>
          )}

          <div className="min-h-0 flex-1 overflow-auto">
            {list.isPending ? (
              <div className="flex h-full items-center justify-center text-fg-3">
                <Spinner className="h-5 w-5" />
              </div>
            ) : list.isError ? (
              <EmptyState title="读取通讯录失败" hint={list.error instanceof Error ? list.error.message : String(list.error)} />
            ) : shown.length === 0 ? (
              <EmptyState
                title={q || tag ? "没有匹配的联系人" : "这里还没有联系人"}
                hint={q ? "换个关键词试试" : tag ? `没有打了「${tag}」标签的联系人` : "收发过的联系人会自动记录；也可以点“导入”从外部通讯录带入"}
              />
            ) : (
              <table className="w-full table-fixed border-collapse text-sm">
                <thead className="sticky top-0 bg-surface text-left text-xs text-fg-3">
                  <tr className="border-b border-line">
                    <Th className="w-[10.5rem] pl-4">姓名</Th>
                    <Th className="w-[11.5rem]">邮箱</Th>
                    <Th>标签 / 备注</Th>
                    <Th className="hidden w-14 @min-[56rem]:table-cell">来源</Th>
                    <Th className="w-[3.25rem] text-right">来往</Th>
                    <Th className="hidden w-[4.75rem] text-right @min-[56rem]:table-cell">最近</Th>
                    <Th className="w-[5.5rem]" />
                  </tr>
                </thead>
                <tbody>
                  {shown.map((c) => (
                    <tr key={c.id} className={cn("group border-b border-line/60 transition-colors hover:bg-surface-2/60", !c.enabled && "bg-surface-2/25")}>
                      <td className="py-2 pl-4">
                        <div className="flex min-w-0 items-center gap-2.5">
                          <Avatar name={c.name} email={c.email} size={28} />
                          <span className={cn("min-w-0 truncate font-medium", !c.enabled && "text-fg-3")}>
                            {c.name || <span className="font-normal text-fg-3">(未填姓名)</span>}
                          </span>
                          {!c.enabled && <span className="shrink-0 rounded bg-surface-2 px-1.5 py-px text-xs text-fg-2">已停用</span>}
                        </div>
                      </td>
                      <td className="select-text truncate text-fg-2" title={c.email}>
                        {c.email}
                      </td>
                      <td>
                        <div className="flex min-w-0 items-center gap-2">
                          <TagCell tag={c.group} options={tagOptions(usedTags)} onPick={(t) => applyTag(c, t)} />
                          <span className="min-w-0 truncate text-fg-2" title={c.note}>
                            {c.note}
                          </span>
                        </div>
                      </td>
                      <td className="hidden @min-[56rem]:table-cell">
                        <span className="whitespace-nowrap rounded bg-surface-2 px-1.5 py-px text-xs text-fg-2">{SOURCE_LABEL[c.source] ?? c.source}</span>
                      </td>
                      <td className="text-right tabular-nums text-fg-2">{c.hit_count}</td>
                      <td className="hidden overflow-hidden whitespace-nowrap text-right text-xs text-fg-3 @min-[56rem]:table-cell">{fmtRelative(c.last_seen)}</td>
                      <td className="overflow-hidden">
                        <div className="flex items-center justify-end gap-0.5 pr-1.5">
                          <IconButton size="sm" label="编辑" onClick={() => setEditing(c)}>
                            <Pencil className="h-3.5 w-3.5" />
                          </IconButton>
                          <IconButton
                            size="sm"
                            label="更多操作"
                            aria-haspopup="menu"
                            aria-expanded={rowMenu?.c.id === c.id}
                            onMouseDown={(e) => e.stopPropagation()}
                            onClick={(e) => {
                              if (rowMenu?.c.id === c.id) {
                                setRowMenu(null);
                                return;
                              }
                              const r = e.currentTarget.getBoundingClientRect();
                              setRowMenu({ x: Math.max(8, r.right - 176), y: r.bottom + 4, c });
                            }}
                          >
                            <MoreHorizontal className="h-4 w-4" />
                          </IconButton>
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>

          {rowMenu && (
            <ContextMenu
              x={rowMenu.x}
              y={rowMenu.y}
              onClose={() => setRowMenu(null)}
              items={[
                {
                  icon: <PenLine />,
                  label: "写信",
                  onClick: () => openCompose({ to: [{ name: rowMenu.c.name, email: rowMenu.c.email }] }),
                },
                {
                  icon: <Power />,
                  label: rowMenu.c.enabled ? "停用" : "启用",
                  onClick: () => setEnabled.mutate({ id: rowMenu.c.id, enabled: !rowMenu.c.enabled }),
                },
                { separator: true, label: "" },
                { icon: <Trash />, label: "删除", danger: true, onClick: () => void remove(rowMenu.c) },
              ]}
            />
          )}

          <ContactDialog
            key={contactKey(editing)}
            contact={editing}
            onClose={() => setEditing(null)}
          />
        </>
      ) : (
        <GroupsView />
      )}
    </section>
  );
}

function Th({ children, className }: { children?: ReactNode; className?: string }) {
  return <th className={cn("overflow-hidden whitespace-nowrap px-2 py-2 font-normal", className)}>{children}</th>;
}

/** 弹窗按编辑对象重挂：state 在组件本体上，key 必须挂在组件调用处才重建表单 */
function contactKey(c: Contact | "new" | null): string {
  return c === null ? "closed" : c === "new" ? "new" : `c${c.id}`;
}

function ContactDialog({ contact, onClose }: { contact: Contact | "new" | null; onClose: () => void }) {
  const save = useSaveContact();
  const groups = useContactGroups();
  const c = contact === "new" ? null : contact;
  const uid = useId();
  const [name, setName] = useState(c?.name ?? "");
  const [email, setEmail] = useState(c?.email ?? "");
  const [group, setGroup] = useState(c?.group ?? "");
  const [note, setNote] = useState(c?.note ?? "");

  if (contact === null) return null;

  const submit = async () => {
    if (!email.trim()) return;
    try {
      // 自动收集的联系人一编辑就转正
      if (c?.source === "auto") await api.promoteContact(c.id);
      await save.mutateAsync({ id: c?.id ?? null, name: name.trim(), email: email.trim(), group: group.trim(), note: note.trim() });
      onClose();
    } catch (e) {
      toastError(e);
    }
  };

  return (
    <SettingsDialog
      title={c ? "编辑联系人" : "添加联系人"}
      onClose={onClose}
      onSubmit={() => void submit()}
      footer={
        <>
          <Button size="lg" variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button size="lg" variant="primary" type="submit" disabled={save.isPending || !email.trim()}>
            保存
          </Button>
        </>
      }
    >
      <div className="space-y-4">
        <SettingsField id={`${uid}-email`} label="邮箱">
          <SettingsInput id={`${uid}-email`} value={email} onChange={(e) => setEmail(e.target.value)} placeholder="name@example.com" autoFocus />
        </SettingsField>
        <SettingsField id={`${uid}-name`} label="姓名">
          <SettingsInput id={`${uid}-name`} value={name} onChange={(e) => setName(e.target.value)} />
        </SettingsField>
        <SettingsField id={`${uid}-group`} label="标签" hint="预置标签可直接下拉选；输入新名字就新建一个，留空 = 不打标签">
          <SettingsInput
            id={`${uid}-group`}
            value={group}
            onChange={(e) => setGroup(e.target.value)}
            list={`${uid}-group-options`}
            placeholder="同事 / 客户 / 家人 / 自定义"
          />
          <datalist id={`${uid}-group-options`}>
            {tagOptions(groups.data ?? []).map((g) => (
              <option key={g} value={g} />
            ))}
          </datalist>
        </SettingsField>
        <SettingsField id={`${uid}-note`} label="备注">
          <SettingsInput id={`${uid}-note`} value={note} onChange={(e) => setNote(e.target.value)} />
        </SettingsField>
        {c?.source === "auto" && <div className="text-[0.857rem] leading-[1.5] text-fg-2">这是自动收集的联系人，保存后会转为正式联系人。</div>}
      </div>
    </SettingsDialog>
  );
}

// ---------- 邮件组 ----------

function GroupsView() {
  const openCompose = useUi((s) => s.openCompose);
  const pushToast = useUi((s) => s.pushToast);
  const del = useDeleteGroup();
  const list = useGroups();
  const [editing, setEditing] = useState<MailGroup | "new" | null>(null);
  const items = list.data ?? [];

  const remove = async (g: MailGroup) => {
    const yes = await ask(`删除邮件组「${g.name}」？成员联系人不受影响。`, { title: "删除邮件组", okLabel: "删除", cancelLabel: "取消" });
    if (!yes) return;
    del.mutate(g.id, { onSuccess: () => pushToast({ kind: "info", text: "已删除邮件组" }) });
  };

  return (
    <>
      <div className="flex h-11 shrink-0 items-center gap-2 border-b border-line px-3">
        <span
          className="min-w-0 flex-1 truncate text-[0.929rem] text-fg-3"
          title="建一个组把常用收件人放在一起，写信时一键插入；成员可以是从通讯录挑的，也可以是临时邮箱。"
        >
          建一个组把常用收件人放在一起，写信时一键插入；成员可以是从通讯录挑的，也可以是临时邮箱。
        </span>
        <Button size="sm" variant="primary" onClick={() => setEditing("new")}>
          <Plus className="h-3.5 w-3.5" />
          新建邮件组
        </Button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {list.isPending ? (
          <div className="flex h-full items-center justify-center text-fg-3">
            <Spinner className="h-5 w-5" />
          </div>
        ) : list.isError ? (
          <EmptyState title="读取邮件组失败" hint={list.error instanceof Error ? list.error.message : String(list.error)} />
        ) : items.length === 0 ? (
          <EmptyState icon={<Users />} title="还没有邮件组" hint="点右上角「新建邮件组」，把一批收件人存成组，写信时整组插入" />
        ) : (
          <table className="w-full border-collapse text-sm">
            <thead className="sticky top-0 bg-surface text-left text-xs text-fg-3">
              <tr className="border-b border-line">
                <Th className="w-48 pl-4">组名</Th>
                <Th>成员</Th>
                <Th className="w-28 text-right">更新</Th>
                <Th className="w-28" />
              </tr>
            </thead>
            <tbody>
              {items.map((g) => (
                <tr key={g.id} className="group border-b border-line/60 transition-colors hover:bg-surface-2/60">
                  <td className="py-2.5 pl-4">
                    <div className="flex items-center gap-2">
                      <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded bg-accent-soft text-accent-fg" aria-hidden>
                        <Users className="h-3.5 w-3.5" />
                      </span>
                      <span className="font-medium">{g.name}</span>
                      <span className="text-xs text-fg-3">{g.members.length} 人</span>
                    </div>
                  </td>
                  <td className="max-w-0">
                    {g.members.length === 0 ? (
                      <span className="text-fg-3">还没有成员</span>
                    ) : (
                      <div className="truncate select-text text-fg-2" title={g.members.map((m) => (m.name ? `${m.name} <${m.email}>` : m.email)).join("，")}>
                        {g.members.map((m) => (m.name ? `${m.name} <${m.email}>` : m.email)).join("，")}
                      </div>
                    )}
                  </td>
                  <td className="text-right text-xs text-fg-3">{fmtRelative(g.updated_at)}</td>
                  <td>
                    <div className="flex items-center justify-end gap-0.5 pr-2">
                      <Button
                        size="sm"
                        variant="ghost"
                        title="给全组写信（展开成逐个收件人）"
                        aria-label="给全组写信"
                        disabled={g.members.length === 0}
                        onClick={() => openCompose({ to: g.members.map((m) => ({ name: m.name, email: m.email })) })}
                        className="w-7 px-0 disabled:opacity-45"
                      >
                        <PenLine className="h-3.5 w-3.5" />
                      </Button>
                      <Button size="sm" variant="ghost" title="编辑" aria-label="编辑" onClick={() => setEditing(g)} className="w-7 px-0">
                        <Pencil className="h-3.5 w-3.5" />
                      </Button>
                      <Button size="sm" variant="danger" title="删除" aria-label="删除" onClick={() => void remove(g)} className="w-7 px-0">
                        <Trash className="h-3.5 w-3.5" />
                      </Button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
      <GroupDialog
        key={groupKey(editing)}
        group={editing}
        onClose={() => setEditing(null)}
      />
    </>
  );
}

function groupKey(g: MailGroup | "new" | null): string {
  return g === null ? "closed" : g === "new" ? "new" : `g${g.id}`;
}

function GroupDialog({ group, onClose }: { group: MailGroup | "new" | null; onClose: () => void }) {
  const save = useSaveGroup();
  const g = group === "new" ? null : group;
  const uid = useId();
  const [name, setName] = useState(g?.name ?? "");
  const [members, setMembers] = useState<GroupMember[]>(g?.members ?? []);

  if (group === null) return null;

  const setRow = (i: number, patch: Partial<GroupMember>) =>
    setMembers((prev) => prev.map((m, idx) => (idx === i ? { ...m, ...patch } : m)));
  const addRow = () => setMembers((prev) => [...prev, { email: "", name: "" }]);
  const removeRow = (i: number) => setMembers((prev) => prev.filter((_, idx) => idx !== i));

  const submit = async () => {
    if (!name.trim()) return;
    const input: MailGroupInput = {
      id: g?.id ?? null,
      name: name.trim(),
      members: members.filter((m) => m.email.trim().includes("@")),
    };
    try {
      await save.mutateAsync(input);
      onClose();
    } catch (e) {
      toastError(e);
    }
  };

  return (
    <SettingsDialog
      title={g ? "编辑邮件组" : "新建邮件组"}
      widthClass="max-w-lg"
      onClose={onClose}
      onSubmit={() => void submit()}
      footer={
        <>
          <Button size="lg" variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button size="lg" variant="primary" type="submit" disabled={save.isPending || !name.trim()}>
            保存
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        <SettingsField id={`${uid}-name`} label="组名">
          <SettingsInput id={`${uid}-name`} value={name} onChange={(e) => setName(e.target.value)} placeholder="客户 / 项目组 / 通知名单" autoFocus />
        </SettingsField>
        <div className="space-y-2">
          <div className="text-[0.857rem] leading-[1.55] text-fg-2">成员（可从通讯录联想，也可以填没有的邮箱）</div>
          {members.map((m, i) => (
            <div key={i} className="flex items-center gap-2">
              <SettingsInput
                value={m.email}
                onChange={(e) => setRow(i, { email: e.target.value })}
                list="group-member-options"
                placeholder="name@example.com"
                aria-label={`成员 ${i + 1} 邮箱`}
                className="min-w-0 flex-1"
              />
              <SettingsInput
                value={m.name}
                onChange={(e) => setRow(i, { name: e.target.value })}
                placeholder="姓名（可选）"
                aria-label={`成员 ${i + 1} 姓名`}
                className="w-32 shrink-0"
              />
              <SettingsIconButton label={`移除成员 ${i + 1}`} danger onClick={() => removeRow(i)}>
                <Trash className="h-4 w-4" />
              </SettingsIconButton>
            </div>
          ))}
          <datalist id="group-member-options">
            {/* 成员邮箱联想来自整个通讯录；轻量做法，量大了再换 suggest 接口 */}
            <MemberOptions />
          </datalist>
          <Button size="lg" variant="secondary" onClick={addRow}>
            <Plus className="h-4 w-4" />
            添加成员
          </Button>
        </div>
      </div>
    </SettingsDialog>
  );
}

function MemberOptions() {
  const list = useContacts("", "");
  return (
    <>
      {(list.data ?? []).map((c) => (
        <option key={c.id} value={c.email}>
          {c.name}
        </option>
      ))}
    </>
  );
}

// ---------- 行内标签下拉 ----------

/** 标签徽章即入口：已打标的直接显示彩色徽章，没打的悬停浮现「+ 标签」，点了弹菜单 */
function TagCell({ tag, options, onPick }: { tag: string; options: string[]; onPick: (t: string) => void }) {
  const [open, setOpen] = useState(false);
  const [rect, setRect] = useState<DOMRect | null>(null);
  const btnRef = useRef<HTMLButtonElement>(null);

  return (
    <>
      <button
        ref={btnRef}
        type="button"
        title="改标签"
        onClick={() => {
          if (open) setOpen(false);
          else {
            setRect(btnRef.current?.getBoundingClientRect() ?? null);
            setOpen(true);
          }
        }}
        className={cn(
          "shrink-0 rounded px-1.5 py-px text-xs transition-opacity",
          tag ? tagColor(tag) : "border border-dashed border-line text-fg-3 opacity-0 group-hover:opacity-100 focus-visible:opacity-100 group-focus-within:opacity-100",
        )}
      >
        {tag || "+ 标签"}
      </button>
      {open && rect && (
        <TagMenu current={tag} options={options} rect={rect} anchor={btnRef.current} onPick={(t) => { setOpen(false); onPick(t); }} onClose={() => setOpen(false)} />
      )}
    </>
  );
}

/**
 * 标签菜单用 fixed 定位：表格容器是 overflow-y-auto，absolute 菜单会被裁掉，
 * 底部几行的菜单尤其看不见。锚点引用一起传进来，点按钮本身不算"点外面"，
 * 不然菜单会被先关掉、click 再把它打开，来回闪。
 */
function TagMenu({
  current,
  options,
  rect,
  anchor,
  onPick,
  onClose,
}: {
  current: string;
  options: string[];
  rect: DOMRect;
  anchor: HTMLElement | null;
  onPick: (t: string) => void;
  onClose: () => void;
}) {
  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      const el = e.target as Element | null;
      if (el?.closest("[data-tag-menu]") || (anchor && anchor.contains(el))) return;
      onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    const onMove = () => onClose();
    document.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    // 滚动/改窗后 fixed 菜单会脱锚，直接关掉最稳
    window.addEventListener("scroll", onMove, true);
    window.addEventListener("resize", onMove);
    return () => {
      document.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", onMove, true);
      window.removeEventListener("resize", onMove);
    };
  }, [onClose, anchor]);

  const left = Math.max(8, Math.min(rect.left, window.innerWidth - 190));
  const style: CSSProperties =
    rect.bottom + 270 > window.innerHeight
      ? { left, bottom: window.innerHeight - rect.top + 4 }
      : { left, top: rect.bottom + 4 };

  return (
    <div data-tag-menu className="animate-rise fixed z-50 max-h-64 w-44 overflow-y-auto rounded-lg border border-line bg-surface p-1 shadow-lg" style={style}>
      {options.map((t) => (
        <button
          key={t}
          type="button"
          onClick={() => onPick(t)}
          className="flex h-8 w-full items-center gap-2 rounded-md px-2 text-left text-[0.929rem] hover:bg-surface-2"
        >
          <span className={cn("h-2 w-2 shrink-0 rounded-full", tagDot(t))} aria-hidden />
          <span className="min-w-0 flex-1 truncate">{t}</span>
          {t === current && <Check className="h-3.5 w-3.5 shrink-0 text-accent" />}
        </button>
      ))}
      {current && (
        <>
          <div className="my-1 h-px bg-line" />
          <button
            type="button"
            onClick={() => onPick("")}
            className="flex h-8 w-full items-center gap-2 rounded-md px-2 text-left text-[0.929rem] text-danger hover:bg-danger/10"
          >
            <X className="h-3.5 w-3.5 shrink-0" />
            清除标签
          </button>
        </>
      )}
    </div>
  );
}
