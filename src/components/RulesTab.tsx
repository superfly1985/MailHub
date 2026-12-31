// 设置里的本地收信规则：只把新邮件归到本地虚拟文件夹，不改邮箱服务器。

import { useQueryClient } from "@tanstack/react-query";
import { ask } from "@tauri-apps/plugin-dialog";
import { Folder, Pencil, Plus, Trash } from "lucide-react";
import { useRef, useState } from "react";

import {
  SettingCard,
  SettingsDialog,
  SettingsField,
  SettingsIconButton,
  SettingsInput,
  SettingsSelect,
} from "./settings-ui";
import { Button, Checkbox, Toggle } from "./ui";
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

interface RuleErrors {
  name?: string;
  conditions?: string;
  folders?: string;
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
  const [errors, setErrors] = useState<RuleErrors>({});
  const [saving, setSaving] = useState(false);
  const [previewOpen, setPreviewOpen] = useState(false);
  const [previewBusy, setPreviewBusy] = useState(false);
  const [applying, setApplying] = useState(false);
  const [report, setReport] = useState<RuleApplyReport | null>(null);
  const nameRef = useRef<HTMLInputElement>(null);

  const folderName = (id: number) => folders.data?.find((f) => f.id === id)?.name ?? `文件夹 ${id}`;
  const refresh = async () => {
    await Promise.all([
      qc.invalidateQueries({ queryKey: ["rules"] }),
      qc.invalidateQueries({ queryKey: ["local-folders"] }),
      qc.invalidateQueries({ queryKey: ["messages"] }),
    ]);
  };

  const openNew = () => {
    setErrors({});
    setEditing({ name: "", enabled: true, conditions: { ...EMPTY_CONDITIONS }, folder_ids: [] });
  };

  const openEdit = (r: LocalRule) => {
    setErrors({});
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
    const next: RuleErrors = {};
    if (!name) next.name = "请填写规则名称";
    if (!hasCondition) next.conditions = "至少设置一个匹配条件";
    if (editing.folder_ids.length === 0) next.folders = "至少选择一个本地文件夹";
    if (next.name || next.conditions || next.folders) {
      setErrors(next);
      if (next.name) nameRef.current?.focus();
      return;
    }
    setErrors({});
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
  const enabledCount = list.filter((r) => r.enabled).length;

  return (
    <div className="space-y-3 px-5 pb-7">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-[0.857rem] text-fg-2">
          {list.length ? `${list.length} 条规则 · ${enabledCount} 条启用` : "还没有规则"}

          {!hasFolders && <span className="ml-2">先在左侧栏新建一个本地文件夹</span>}
        </span>
        <div className="flex flex-wrap items-center gap-1.5">
          <Button
            size="lg"
            onClick={() => void openPreview()}
            disabled={!list.some((r) => r.enabled) || !hasFolders}
          >
            应用到已有邮件
          </Button>
          <Button size="lg" variant="primary" onClick={openNew} disabled={!hasFolders}>
            <Plus className="h-4 w-4" />
            新建规则
          </Button>
        </div>
      </div>

      {rules.isPending ? (
        <div className="text-[0.929rem] text-fg-2">正在读取规则…</div>
      ) : list.length === 0 ? (
        <div className="rounded-[0.929rem] border border-dashed border-line px-4 py-10 text-center text-[0.929rem] text-fg-2">
          还没有收信规则。新建规则后，新到的邮件会按条件自动归到本地文件夹。
        </div>
      ) : (
        <div className="space-y-2.5">
          {list.map((r) => (
            <SettingCard key={r.id}>
              <div className="flex flex-col gap-3 p-4 @min-[25rem]:flex-row @min-[25rem]:items-start @min-[25rem]:justify-between">
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="text-[0.964rem] font-semibold leading-snug text-fg">{r.name}</span>
                    {!r.enabled && (
                      <span className="rounded-[0.357rem] bg-surface-2 px-1.5 py-0.5 text-[0.786rem] text-fg-2">已停用</span>
                    )}
                  </div>
                  <div className="mt-1 text-[0.857rem] leading-[1.55] text-fg-2">{summarize(r)}</div>
                  <div className="mt-2 flex flex-wrap gap-1.5">
                    {r.folder_ids.map((id) => (
                      <span
                        key={id}
                        className="inline-flex h-[1.571rem] items-center gap-1 rounded-[0.429rem] bg-surface-2 px-1.5 text-[0.857rem] text-fg-2"
                      >
                        <Folder className="h-3 w-3" />
                        {folderName(id)}
                      </span>
                    ))}
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-1">
                  <div className="mr-1 flex items-center gap-1.5 text-[0.857rem] text-fg-2">
                    <span>启用</span>
                    <Toggle
                      checked={r.enabled}
                      onChange={() => void toggleEnabled(r)}
                      ariaLabel={`启用规则：${r.name}`}
                    />
                  </div>
                  <SettingsIconButton label="编辑规则" onClick={() => openEdit(r)}>
                    <Pencil className="h-4 w-4" />
                  </SettingsIconButton>
                  <SettingsIconButton label="删除规则" danger onClick={() => void remove(r)}>
                    <Trash className="h-4 w-4" />
                  </SettingsIconButton>
                </div>
              </div>
            </SettingCard>
          ))}
        </div>
      )}

      {editing && (
        <SettingsDialog
          title={editing.id ? "编辑收信规则" : "新建收信规则"}
          widthClass="max-w-[34rem]"
          onClose={() => setEditing(null)}
          onSubmit={() => void save()}
          footer={
            <>
              <Button size="lg" variant="ghost" onClick={() => setEditing(null)}>
                取消
              </Button>
              <Button size="lg" variant="primary" type="submit" disabled={saving}>
                {saving ? "保存中…" : "保存规则"}
              </Button>
            </>
          }
        >
          <div className="space-y-3.5 pt-1">
            <SettingsField id="rule-name" label="规则名称" error={errors.name}>
              <SettingsInput
                id="rule-name"
                inputRef={nameRef}
                value={editing.name}
                error={errors.name}
                onChange={(e) => {
                  setEditing({ ...editing, name: e.target.value });
                  if (errors.name) setErrors((p) => ({ ...p, name: undefined }));
                }}
                autoFocus
                maxLength={80}
                placeholder="比如：发票邮件归档"
              />
            </SettingsField>

            <div className="space-y-3 rounded-[0.714rem] border border-line bg-panel p-3.5">
              <div className="text-[0.929rem] font-medium text-fg">匹配条件（填写的条件全部满足）</div>
              <div className="grid grid-cols-1 gap-3 @min-[30rem]:grid-cols-2">
                <SettingsField id="rule-from" label="发件人包含">
                  <SettingsInput
                    id="rule-from"
                    value={editing.conditions.from}
                    onChange={(e) => {
                      setEditing({ ...editing, conditions: { ...editing.conditions, from: e.target.value } });
                      if (errors.conditions) setErrors((p) => ({ ...p, conditions: undefined }));
                    }}
                    placeholder="姓名或邮箱"
                  />
                </SettingsField>
                <SettingsField id="rule-to" label="收件人包含">
                  <SettingsInput
                    id="rule-to"
                    value={editing.conditions.to}
                    onChange={(e) => {
                      setEditing({ ...editing, conditions: { ...editing.conditions, to: e.target.value } });
                      if (errors.conditions) setErrors((p) => ({ ...p, conditions: undefined }));
                    }}
                    placeholder="姓名或邮箱"
                  />
                </SettingsField>
                <SettingsField id="rule-subject" label="主题包含">
                  <SettingsInput
                    id="rule-subject"
                    value={editing.conditions.subject}
                    onChange={(e) => {
                      setEditing({ ...editing, conditions: { ...editing.conditions, subject: e.target.value } });
                      if (errors.conditions) setErrors((p) => ({ ...p, conditions: undefined }));
                    }}
                  />
                </SettingsField>
                <SettingsField id="rule-keywords" label="关键词包含">
                  <SettingsInput
                    id="rule-keywords"
                    value={editing.conditions.keywords}
                    onChange={(e) => {
                      setEditing({ ...editing, conditions: { ...editing.conditions, keywords: e.target.value } });
                      if (errors.conditions) setErrors((p) => ({ ...p, conditions: undefined }));
                    }}
                    placeholder="主题或正文"
                  />
                </SettingsField>
              </div>
              <SettingsField id="rule-attachments" label="附件">
                <SettingsSelect
                  id="rule-attachments"
                  value={
                    editing.conditions.has_attachments === null ? "" : editing.conditions.has_attachments ? "yes" : "no"
                  }
                  onChange={(e) => {
                    setEditing({
                      ...editing,
                      conditions: {
                        ...editing.conditions,
                        has_attachments: e.target.value === "" ? null : e.target.value === "yes",
                      },
                    });
                    if (errors.conditions) setErrors((p) => ({ ...p, conditions: undefined }));
                  }}
                >
                  <option value="">不限</option>
                  <option value="yes">必须带附件</option>
                  <option value="no">必须不带附件</option>
                </SettingsSelect>
              </SettingsField>
              {errors.conditions && (
                <div role="alert" className="text-[0.857rem] leading-[1.5] text-danger">
                  {errors.conditions}
                </div>
              )}
            </div>

            <div className="space-y-2.5 rounded-[0.714rem] border border-line bg-panel p-3.5">
              <div className="text-[0.929rem] font-medium text-fg">加入本地文件夹</div>
              <div className="flex flex-wrap gap-x-5 gap-y-2.5">
                {(folders.data ?? []).map((f) => {
                  const checked = editing.folder_ids.includes(f.id);
                  return (
                    <Checkbox
                      key={f.id}
                      size="md"
                      checked={checked}
                      onChange={(next) => {
                        setEditing({
                          ...editing,
                          folder_ids: next
                            ? [...new Set([...editing.folder_ids, f.id])]
                            : editing.folder_ids.filter((id) => id !== f.id),
                        });
                        if (errors.folders) setErrors((p) => ({ ...p, folders: undefined }));
                      }}
                      label={f.name}
                    />
                  );
                })}
              </div>
              {errors.folders && (
                <div role="alert" className="text-[0.857rem] leading-[1.5] text-danger">
                  {errors.folders}
                </div>
              )}
              <p className="text-[0.857rem] leading-[1.55] text-fg-2">
                只改变 MailHub 内的本地归类，不会移动服务器上的邮件，也不会改服务器文件夹或标记。
              </p>
            </div>

            <div className="rounded-[0.714rem] border border-line bg-panel px-3.5 py-2">
              <Toggle
                checked={editing.enabled}
                onChange={(v) => setEditing({ ...editing, enabled: v })}
                label="启用这条规则（只处理启用后新同步的邮件）"
              />
            </div>
          </div>
        </SettingsDialog>
      )}

      {previewOpen && (
        <SettingsDialog
          title="应用到已有邮件"
          widthClass="max-w-[28rem]"
          onClose={() => setPreviewOpen(false)}
          footer={
            <>
              <Button size="lg" variant="ghost" onClick={() => setPreviewOpen(false)}>
                取消
              </Button>
              <Button
                size="lg"
                variant="primary"
                disabled={previewBusy || !report || applying}
                onClick={() => void applyExisting()}
              >
                {applying ? "应用中…" : "确认应用"}
              </Button>
            </>
          }
        >
          <div className="space-y-3 pt-1 text-[0.929rem] leading-[1.65]">
            {previewBusy || !report ? (
              <div className="text-fg-2">正在统计匹配邮件…</div>
            ) : (
              <>
                <div>
                  将匹配 <b>{report.matched}</b> 封已有邮件，新增 <b>{report.added}</b> 个本地文件夹归类关系。已有归类不会重复添加。
                </div>
                {report.rules.length > 0 && (
                  <div className="space-y-1.5 rounded-[0.643rem] bg-surface-2/70 p-3 text-[0.857rem]">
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
                <p className="text-[0.857rem] leading-[1.55] text-fg-2">
                  只影响本地虚拟文件夹，不会改邮箱服务器上的邮件。
                </p>
              </>
            )}
          </div>
        </SettingsDialog>
      )}
    </div>
  );
}
