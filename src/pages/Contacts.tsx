// 通讯录：搜索、分组、增删改，和外部通讯录（global-mail 的 contacts.json）双向同步。

import { useQueryClient } from "@tanstack/react-query";
import { ask } from "@tauri-apps/plugin-dialog";
import { ArrowDownToLine, ArrowUpFromLine, Pencil, PenLine, Plus, Power, Search, Trash } from "lucide-react";
import { useState, type ReactNode } from "react";

import { Avatar } from "../components/Avatar";
import { Button, EmptyState, Field, Input, Modal, Spinner } from "../components/ui";
import { api } from "../lib/api";
import { cn } from "../lib/cn";
import { fmtRelative } from "../lib/format";
import { useContactCounts, useContactGroups, useContacts, useDebounced, useDeleteContact, useSaveContact, useSetContactEnabled } from "../lib/queries";
import { toastError, useUi } from "../lib/store";
import type { Contact } from "../lib/types";

const SOURCES = [
  { key: "", label: "全部" },
  { key: "manual", label: "手工添加" },
  { key: "import", label: "导入" },
  { key: "auto", label: "自动收集" },
];

const SOURCE_LABEL: Record<string, string> = { manual: "手工", import: "导入", auto: "自动" };

export function Contacts() {
  const qc = useQueryClient();
  const pushToast = useUi((s) => s.pushToast);
  const openCompose = useUi((s) => s.openCompose);
  const deleteContact = useDeleteContact();
  const setEnabled = useSetContactEnabled();
  const [search, setSearch] = useState("");
  const q = useDebounced(search.trim(), 200);
  const [source, setSource] = useState("");
  const [editing, setEditing] = useState<Contact | "new" | null>(null);
  const [busy, setBusy] = useState(false);

  const list = useContacts(q, source);
  const counts = useContactCounts();
  const items = list.data ?? [];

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
    <section className="flex min-h-0 min-w-0 flex-1 flex-col bg-surface">
      <div className="flex h-12 shrink-0 items-center gap-2 border-b border-line px-4">
        <h1 className="text-[1.071rem] font-semibold">通讯录</h1>
        {counts.data && (
          <span className="text-xs text-fg-3">
            共 {counts.data.total} 位，其中 {counts.data.auto} 位来自邮件往来
          </span>
        )}
      </div>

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

      <div className="min-h-0 flex-1 overflow-y-auto">
        {list.isPending ? (
          <div className="flex h-full items-center justify-center text-fg-3">
            <Spinner className="h-5 w-5" />
          </div>
        ) : list.isError ? (
          <EmptyState title="读取通讯录失败" hint={list.error instanceof Error ? list.error.message : String(list.error)} />
        ) : items.length === 0 ? (
          <EmptyState
            title={q ? "没有匹配的联系人" : "这里还没有联系人"}
            hint={q ? "换个关键词试试" : "收发过的联系人会自动记录；也可以点“导入”从外部通讯录带入"}
          />
        ) : (
          <table className="w-full border-collapse text-sm">
            <thead className="sticky top-0 bg-surface text-left text-xs text-fg-3">
              <tr className="border-b border-line">
                <Th className="w-56 pl-4">姓名</Th>
                <Th className="w-80">邮箱</Th>
                <Th>分组 / 备注</Th>
                <Th className="w-16">来源</Th>
                <Th className="w-16 text-right">来往</Th>
                <Th className="w-24 text-right">最近</Th>
                <Th className="w-28" />
              </tr>
            </thead>
            <tbody>
              {items.map((c) => (
                <tr key={c.id} className={cn("group border-b border-line/60 transition-colors hover:bg-surface-2/60", !c.enabled && "opacity-55")}>
                  <td className="py-2 pl-4">
                    <div className="flex items-center gap-2.5">
                      <Avatar name={c.name} email={c.email} size={28} />
                      <span className="truncate font-medium">{c.name || <span className="font-normal text-fg-3">(未填姓名)</span>}</span>
                      {!c.enabled && <span className="shrink-0 rounded bg-surface-2 px-1.5 py-px text-xs text-fg-3">已停用</span>}
                    </div>
                  </td>
                  <td className="select-text text-fg-2">{c.email}</td>
                  <td className="max-w-64">
                    <div className="truncate text-fg-2">
                      {c.group && <span className="mr-2 rounded bg-surface-2 px-1.5 py-px text-xs">{c.group}</span>}
                      {c.note}
                    </div>
                  </td>
                  <td>
                    <span className={cn("rounded px-1.5 py-px text-xs", c.source === "auto" ? "bg-surface-2 text-fg-3" : "bg-accent-soft text-accent-fg")}>
                      {SOURCE_LABEL[c.source] ?? c.source}
                    </span>
                  </td>
                  <td className="text-right tabular-nums text-fg-2">{c.hit_count}</td>
                  <td className="text-right text-xs text-fg-3">{fmtRelative(c.last_seen)}</td>
                  <td>
                    <div className="flex items-center justify-end gap-0.5 pr-2 opacity-0 transition-opacity group-hover:opacity-100">
                      <Button
                        size="sm"
                        variant="ghost"
                        title={c.enabled ? "停用（写信联想不再带出）" : "启用"}
                        aria-label={c.enabled ? "停用" : "启用"}
                        onClick={() => setEnabled.mutate({ id: c.id, enabled: !c.enabled })}
                        className={cn(c.enabled ? "text-fg-2" : "text-accent")}
                      >
                        <Power className="h-3.5 w-3.5" />
                      </Button>
                      <Button size="sm" variant="ghost" title="写信" aria-label="写信" onClick={() => openCompose({ to: [{ name: c.name, email: c.email }] })}>
                        <PenLine className="h-3.5 w-3.5" />
                      </Button>
                      <Button size="sm" variant="ghost" title="编辑" aria-label="编辑" onClick={() => setEditing(c)}>
                        <Pencil className="h-3.5 w-3.5" />
                      </Button>
                      <Button size="sm" variant="danger" title="删除" aria-label="删除" onClick={() => void remove(c)}>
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

      <ContactDialog contact={editing} onClose={() => setEditing(null)} />
    </section>
  );
}

function Th({ children, className }: { children?: ReactNode; className?: string }) {
  return <th className={cn("px-2 py-2 font-normal", className)}>{children}</th>;
}

function ContactDialog({ contact, onClose }: { contact: Contact | "new" | null; onClose: () => void }) {
  const save = useSaveContact();
  const groups = useContactGroups();
  const c = contact === "new" ? null : contact;
  const [name, setName] = useState(c?.name ?? "");
  const [email, setEmail] = useState(c?.email ?? "");
  const [group, setGroup] = useState(c?.group ?? "");
  const [note, setNote] = useState(c?.note ?? "");
  const key = contact === null ? "closed" : contact === "new" ? "new" : String(contact.id);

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
    <Modal
      open={contact !== null}
      onClose={onClose}
      title={c ? "编辑联系人" : "添加联系人"}
      width="max-w-md"
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button variant="primary" disabled={save.isPending || !email.trim()} onClick={() => void submit()}>
            保存
          </Button>
        </>
      }
    >
      {/* key 变了就重建表单，换一个人编辑时不会带着上一个人的内容 */}
      <div key={key} className="space-y-4 p-5">
        <Field label="邮箱">
          <Input value={email} onChange={(e) => setEmail(e.target.value)} placeholder="name@example.com" autoFocus />
        </Field>
        <Field label="姓名">
          <Input value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <Field label="分组" hint="可以直接下拉选已有的分组，也可以输入新的">
          <Input value={group} onChange={(e) => setGroup(e.target.value)} list="contact-group-options" placeholder="同事 / 客户 / 家人" />
          <datalist id="contact-group-options">
            {(groups.data ?? []).map((g) => (
              <option key={g} value={g} />
            ))}
          </datalist>
        </Field>
        <Field label="备注">
          <Input value={note} onChange={(e) => setNote(e.target.value)} />
        </Field>
        {c?.source === "auto" && <div className="text-xs text-fg-3">这是自动收集的联系人，保存后会转为正式联系人。</div>}
      </div>
    </Modal>
  );
}
