// 设置里的本地收信规则：只把新邮件归到本地虚拟文件夹，不改邮箱服务器。

import { useQueryClient } from "@tanstack/react-query";
import { ask } from "@tauri-apps/plugin-dialog";
import { Pencil, Plus, Trash } from "lucide-react";
import { useState } from "react";

import { Button, Checkbox, Field, Input, Modal, Select, Toggle } from "./ui";
import { api } from "../lib/api";
import { useLocalFolders, useRules } from "../lib/queries";
import { toastError, useUi } from "../lib/store";
import type { LocalRule, LocalRuleInput, RuleApplyReport, RuleConditions } from "../lib/types";

const EMPTY_CONDITIONS: RuleConditions = { from: "", to: "", subject: "", keywords: "", has_attachments: null };

interface RuleDraft {
  id?: number;
  name: string;
  enabled: boolean;
  conditions: RuleConditions;
  folder_ids: number[];
}

function summarize(rule: LocalRule): string {
  const c = rule.conditions;
  const parts: string[] = [];
  if (c.from.trim()) parts.push(`发件人含“${c.from.trim()}”`);
  if (c.to.trim()) parts.push(`收件人含“${c.to.trim()}”`);
  if (c.subject.trim()) parts.push(`主题含“${c.subject.trim()}”`);
  if (c.keywords.trim()) parts.push(`关键词含“${c.keywords.trim()}”`);
  if (c.has_attachments === true) parts.push("有附件");
  if (c.has_attachments === false) parts.push("无附件");
  return parts.join(" 且 ") || "未设置条件";
}

export function RulesTab() {
  const rules = useRules();
  const folders = useLocalFolders();
  const qc = useQueryClient();
  const pushToast = useUi((s) => s.pushToast);
  const [editing, setEditing] = useState<RuleDraft | null>(null);
  const [saving, setSaving] = useState(false);
  const [previewOpen, setPreviewOpen] = useState(false);
  const [previewBusy, setPreviewBusy] = useState(false);
  const [applying, setApplying] = useState(false);
  const [report, setReport] = useState<RuleApplyReport | null>(null);

  const folderName = (id: number) => folders.data?.find((f) => f.id === id)?.name ?? `文件夹 ${id}`;
  const refresh = async () => {
    await Promise.all([
      qc.invalidateQueries({ queryKey: ["rules"] }),
      qc.invalidateQueries({ queryKey: ["local-folders"] }),
      qc.invalidateQueries({ queryKey: ["messages"] }),
    ]);
  };

  const openNew = () => {
    setEditing({ name: "", enabled: true, conditions: { ...EMPTY_CONDITIONS }, folder_ids: [] });
  };

  const openEdit = (r: LocalRule) => {
    setEditing({
      id: r.id,
      name: r.name,
      enabled: r.enabled,
      conditions: { ...r.conditions },
      folder_ids: [...r.folder_ids],
    });
  };

  const save = async () => {
    if (!editing || saving) return;
    const name = editing.name.trim();
    const conditions: RuleConditions = {
      from: editing.conditions.from.trim(),
      to: editing.conditions.to.trim(),
      subject: editing.conditions.subject.trim(),
      keywords: editing.conditions.keywords.trim(),
      has_attachments: editing.conditions.has_attachments,
    };
    const hasCondition =
      !!(conditions.from || conditions.to || conditions.subject || conditions.keywords) || conditions.has_attachments !== null;
    if (!name) {
      pushToast({ kind: "warning", text: "请填写规则名称" });
      return;
    }
    if (!hasCondition) {
      pushToast({ kind: "warning", text: "至少设置一个匹配条件" });
      return;
    }
    if (editing.folder_ids.length === 0) {
      pushToast({ kind: "warning", text: "至少选择一个本地文件夹" });
      return;
    }
    setSaving(true);
    try {
      const input: LocalRuleInput = {
        id: editing.id ?? null,
        name,
        enabled: editing.enabled,
        conditions,
        folder_ids: editing.folder_ids,
      };
      await api.saveRule(input);
      setEditing(null);
      await refresh();
    } catch (e) {
      toastError(e);
    } finally {
      setSaving(false);
    }
  };

  const remove = async (r: LocalRule) => {
    const yes = await ask(`删除规则“${r.name}”？已经归好的本地文件夹关系不会撤销。`, {
      title: "删除规则",
      kind: "warning",
      okLabel: "删除",
      cancelLabel: "取消",
    });
    if (!yes) return;
    try {
      await api.deleteRule(r.id);
      await refresh();
    } catch (e) {
      toastError(e);
    }
  };

  const toggleEnabled = async (r: LocalRule) => {
    try {
      await api.saveRule({
        id: r.id,
        name: r.name,
        enabled: !r.enabled,
        conditions: r.conditions,
        folder_ids: r.folder_ids,
      });
      await refresh();
    } catch (e) {
      toastError(e);
    }
  };

  const openPreview = async () => {
    setPreviewOpen(true);
    setReport(null);
    setPreviewBusy(true);
    try {
      setReport(await api.applyRules(null, true));
    } catch (e) {
      toastError(e);
      setPreviewOpen(false);
    } finally {
      setPreviewBusy(false);
    }
  };

  const applyExisting = async () => {
    if (applying) return;
    setApplying(true);
    try {
      const r = await api.applyRules(null, false);
      setReport(r);
      setPreviewOpen(false);
      await refresh();
      pushToast({ kind: "success", text: `已应用到已有邮件：匹配 ${r.matched} 封，新增 ${r.added} 个本地归类` });
    } catch (e) {
      toastError(e);
    } finally {
      setApplying(false);
    }
  };

  const list = rules.data ?? [];
  const hasFolders = (folders.data?.length ?? 0) > 0;

  return (
    <div className="mx-auto w-full max-w-2xl space-y-5">
      <div>
        <h2 className="text-[1.071rem] font-semibold">本地收信规则</h2>
        <p className="mt-1 text-[0.929rem] leading-relaxed text-fg-2">
          规则只在 MailHub 同步新邮件时执行，把命中的邮件加入本地文件夹；不改或回传邮箱服务器。默认只处理规则启用后新同步的邮件。
        </p>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <Button variant="primary" onClick={openNew} disabled={!hasFolders}>
          <Plus className="h-4 w-4" />
          新建规则
        </Button>
        <Button onClick={() => void openPreview()} disabled={!list.some((r) => r.enabled) || !hasFolders}>
          应用到已有邮件
        </Button>
        {!hasFolders && <span className="text-xs text-fg-3">先在左侧栏新建一个本地文件夹</span>}
      </div>

      {rules.isPending ? (
        <div className="text-sm text-fg-3">正在读取规则…</div>
      ) : list.length === 0 ? (
        <div className="rounded-lg border border-dashed border-line px-4 py-8 text-center text-[0.929rem] text-fg-3">
          还没有收信规则。新建规则后，新到的邮件会按条件自动归到本地文件夹。
        </div>
      ) : (
        <div className="space-y-2">
          {list.map((r) => (
            <div key={r.id} className="rounded-lg border border-line bg-surface p-3.5">
              <div className="flex items-start gap-3">
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <span className="truncate text-sm font-medium">{r.name}</span>
                    {!r.enabled && <span className="shrink-0 rounded bg-surface-2 px-1.5 py-px text-xs text-fg-3">已停用</span>}
                  </div>
                  <div className="mt-1 text-xs leading-relaxed text-fg-2">{summarize(r)}</div>
                  <div className="mt-1.5 flex flex-wrap gap-1">
                    {r.folder_ids.map((id) => (
                      <span key={id} className="rounded bg-surface-2 px-1.5 py-px text-xs text-fg-2">
                        {folderName(id)}
                      </span>
                    ))}
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-1">
                  <Toggle checked={r.enabled} onChange={() => void toggleEnabled(r)} />
                  <Button size="sm" variant="ghost" onClick={() => openEdit(r)} title="编辑规则" aria-label="编辑规则">
                    <Pencil className="h-3.5 w-3.5" />
                  </Button>
                  <Button size="sm" variant="ghost" className="text-danger hover:bg-danger/10" onClick={() => void remove(r)} title="删除规则" aria-label="删除规则">
                    <Trash className="h-3.5 w-3.5" />
                  </Button>
                </div>
              </div>
            </div>
          ))}
        </div>
      )}

      {editing && (
        <Modal
          open
          onClose={() => setEditing(null)}
          title={editing.id ? "编辑收信规则" : "新建收信规则"}
          width="max-w-xl"
          footer={
            <>
              <Button onClick={() => setEditing(null)}>取消</Button>
              <Button variant="primary" disabled={saving} onClick={() => void save()}>
                {saving ? "保存中…" : "保存规则"}
              </Button>
            </>
          }
        >
          <div className="space-y-4 p-5">
            <Field label="规则名称">
              <Input
                value={editing.name}
                onChange={(e) => setEditing({ ...editing, name: e.target.value })}
                autoFocus
                maxLength={80}
                placeholder="比如：发票邮件归档"
              />
            </Field>
            <div className="space-y-3 rounded-lg border border-line p-3.5">
              <div className="text-[0.929rem] font-medium">匹配条件（填写的条件全部满足）</div>
              <div className="grid grid-cols-2 gap-3">
                <Field label="发件人包含">
                  <Input value={editing.conditions.from} onChange={(e) => setEditing({ ...editing, conditions: { ...editing.conditions, from: e.target.value } })} placeholder="姓名或邮箱" />
                </Field>
                <Field label="收件人包含">
                  <Input value={editing.conditions.to} onChange={(e) => setEditing({ ...editing, conditions: { ...editing.conditions, to: e.target.value } })} placeholder="姓名或邮箱" />
                </Field>
                <Field label="主题包含">
                  <Input value={editing.conditions.subject} onChange={(e) => setEditing({ ...editing, conditions: { ...editing.conditions, subject: e.target.value } })} />
                </Field>
                <Field label="关键词包含">
                  <Input value={editing.conditions.keywords} onChange={(e) => setEditing({ ...editing, conditions: { ...editing.conditions, keywords: e.target.value } })} placeholder="主题或正文" />
                </Field>
              </div>
              <Field label="附件">
                <Select
                  value={editing.conditions.has_attachments === null ? "" : editing.conditions.has_attachments ? "yes" : "no"}
                  onChange={(e) =>
                    setEditing({
                      ...editing,
                      conditions: {
                        ...editing.conditions,
                        has_attachments: e.target.value === "" ? null : e.target.value === "yes",
                      },
                    })
                  }
                >
                  <option value="">不限</option>
                  <option value="yes">必须带附件</option>
                  <option value="no">必须不带附件</option>
                </Select>
              </Field>
            </div>
            <div className="space-y-2 rounded-lg border border-line p-3.5">
              <div className="text-[0.929rem] font-medium">加入本地文件夹</div>
              <div className="flex flex-wrap gap-x-5 gap-y-2">
                {(folders.data ?? []).map((f) => {
                  const checked = editing.folder_ids.includes(f.id);
                  return (
                    <Checkbox
                      key={f.id}
                      checked={checked}
                      onChange={(next) =>
                        setEditing({
                          ...editing,
                          folder_ids: next
                            ? [...new Set([...editing.folder_ids, f.id])]
                            : editing.folder_ids.filter((id) => id !== f.id),
                        })
                      }
                      label={f.name}
                    />
                  );
                })}
              </div>
              <p className="text-xs leading-relaxed text-fg-3">只改变 MailHub 内的本地归类，不会移动服务器上的邮件，也不会改服务器文件夹或标记。</p>
            </div>
            <Toggle checked={editing.enabled} onChange={(v) => setEditing({ ...editing, enabled: v })} label="启用这条规则（只处理启用后新同步的邮件）" />
          </div>
        </Modal>
      )}

      {previewOpen && (
        <Modal
          open
          onClose={() => setPreviewOpen(false)}
          title="应用到已有邮件"
          width="max-w-md"
          footer={
            <>
              <Button onClick={() => setPreviewOpen(false)}>取消</Button>
              <Button variant="primary" disabled={previewBusy || !report || applying} onClick={() => void applyExisting()}>
                {applying ? "应用中…" : "确认应用"}
              </Button>
            </>
          }
        >
          <div className="space-y-3 p-5 text-[0.929rem]">
            {previewBusy || !report ? (
              <div className="text-fg-3">正在统计匹配邮件…</div>
            ) : (
              <>
                <div>
                  将匹配 <b>{report.matched}</b> 封已有邮件，新增 <b>{report.added}</b> 个本地文件夹归类关系。已有归类不会重复添加。
                </div>
                {report.rules.length > 0 && (
                  <div className="space-y-1 rounded-md bg-surface-2 p-3 text-xs">
                    {report.rules.map((r) => (
                      <div key={r.rule_id} className="flex items-center justify-between gap-2">
                        <span className="truncate">{r.name}</span>
                        <span className="shrink-0 tabular-nums text-fg-2">
                          匹配 {r.matched} 封 / 新增 {r.added}
                        </span>
                      </div>
                    ))}
                  </div>
                )}
                <p className="text-xs leading-relaxed text-fg-3">只影响本地虚拟文件夹，不会改邮箱服务器上的邮件。</p>
              </>
            )}
          </div>
        </Modal>
      )}
    </div>
  );
}
