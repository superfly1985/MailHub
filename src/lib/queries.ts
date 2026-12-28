// 服务端数据的读写：所有列表都走这里，事件来了统一刷新。

import {
  keepPreviousData,
  type QueryClient,
  useMutation,
  useQueries,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { ask } from "@tauri-apps/plugin-dialog";
import { useEffect, useState } from "react";

import { api } from "./api";
import { toastError, useUi } from "./store";
import { finishCompose, notifyIfPopout } from "./windows";
import type { MailGroupInput, MsgFilter, SendRequest } from "./types";

export const useAccounts = () => useQuery({ queryKey: ["accounts"], queryFn: api.accounts });

export const useSettings = () => useQuery({ queryKey: ["settings"], queryFn: api.settings });

export const usePresets = () => useQuery({ queryKey: ["presets"], queryFn: api.presets, staleTime: Infinity });

export const useFolders = (accountId?: string | null) =>
  useQuery({ queryKey: ["folders", accountId], queryFn: () => api.folders(accountId!), enabled: !!accountId });

export const useLocalFolders = () =>
  useQuery({ queryKey: ["local-folders"], queryFn: api.localFolders, staleTime: 5_000 });

export const useRules = () =>
  useQuery({ queryKey: ["rules"], queryFn: api.rules, staleTime: 5_000 });

/** 每个启用的账号一份文件夹列表，顺序和账号列表一致 */
export function useAllFolders() {
  const accounts = useAccounts();
  const enabled = (accounts.data ?? []).filter((a) => a.enabled);
  const lists = useQueries({
    queries: enabled.map((a) => ({ queryKey: ["folders", a.id], queryFn: () => api.folders(a.id) })),
  });
  return enabled.map((a, i) => ({ account: a, folders: lists[i].data ?? [] }));
}

export const useDrafts = () => useQuery({ queryKey: ["drafts"], queryFn: () => api.drafts() });

export function useDebounced<T>(value: T, ms: number): T {
  const [v, setV] = useState(value);
  useEffect(() => {
    const t = window.setTimeout(() => setV(value), ms);
    return () => window.clearTimeout(t);
  }, [value, ms]);
  return v;
}

const refreshLists = (qc: QueryClient) =>
  Promise.all([
    qc.invalidateQueries({ queryKey: ["messages"] }),
    qc.invalidateQueries({ queryKey: ["folders"] }),
    qc.invalidateQueries({ queryKey: ["accounts"] }),
    qc.invalidateQueries({ queryKey: ["drafts"] }),
    qc.invalidateQueries({ queryKey: ["message"] }),
    qc.invalidateQueries({ queryKey: ["local-folders"] }),
  ]);

const refreshStats = (qc: QueryClient) => qc.invalidateQueries({ queryKey: ["stats"] });

/** 当前列表。搜索框停顿 250ms 再查；切换文件夹时旧内容留着不闪 */
export function useMessages() {
  const selection = useUi((s) => s.selection);
  const rawQuery = useUi((s) => s.query);
  const filter = useUi((s) => s.filter);
  const limit = useUi((s) => s.limit);
  const query = useDebounced(rawQuery, 250);

  const body: MsgFilter | null = selection.drafts
    ? null
    : {
        query: query.trim() || null,
        unread_only: filter === "unread",
        attachments_only: filter === "attachments",
        // 星标筛选 chip 也要过滤，不然切到"星标"还是全量列表
        starred_only: filter === "starred",
        limit,
        offset: 0,
        ...(selection.starred
          ? { starred_only: true }
          : selection.localFolderId
            ? { local_folder_id: selection.localFolderId }
            : {
                account_id: selection.scope === "all" ? null : selection.scope,
                folder_id: selection.folderId ?? null,
                role: selection.folderId ? null : (selection.role ?? null),
              }),
      };

  return useQuery({
    queryKey: ["messages", body],
    queryFn: () => api.messages(body!),
    enabled: !!body,
    placeholderData: keepPreviousData,
    staleTime: 5_000,
  });
}

type FlagFields = { id: number; unread: boolean; starred: boolean };

export const useMessage = (id: number | null) =>
  useQuery({
    queryKey: ["message", id],
    queryFn: () => api.message(id!),
    enabled: id !== null,
    staleTime: Infinity,
  });

/** 标记、删除、移动：先在列表缓存里改掉，再让后端同步到服务器 */
export function useMailActions() {
  const qc = useQueryClient();
  const pushToast = useUi((s) => s.pushToast);

  const finish = async (r: { warning: string | null; warnings?: string[] }) => {
    await refreshLists(qc);
    // 在独立窗口里操作的，主窗口的列表也要跟上
    void notifyIfPopout();
    const warning = r.warning ?? r.warnings?.filter(Boolean).join("；");
    if (warning) pushToast({ kind: "warning", text: warning });
  };

  const run = async (action: () => Promise<void>) => {
    try {
      await action();
    } catch (e) {
      toastError(e);
      // 乐观更新在服务器失败时从本地重新拉一遍，避免界面和数据库各说各话
      await refreshLists(qc);
    }
  };

  const clearSelectionFor = (ids: number[]) => {
    const ui = useUi.getState();
    if (ui.selectedId !== null && ids.includes(ui.selectedId)) {
      ui.select(null);
    } else if ([...ui.selectedIds].some((id) => ids.includes(id))) {
      ui.clearSelected();
    }
  };

  const setFlags = async (ids: number[], flags: { unread?: boolean; starred?: boolean }) => {
    if (ids.length === 0) return;
    const unique = [...new Set(ids)];
    const patch = (m: FlagFields) => (unique.includes(m.id) ? { ...m, ...flags } : m);
    qc.setQueriesData<{ messages: FlagFields[]; total: number }>({ queryKey: ["messages"] }, (old) =>
      old ? { ...old, messages: old.messages.map(patch) } : old,
    );
    qc.setQueriesData<FlagFields>({ queryKey: ["message"] }, (old) => (old ? patch(old) : old));
    await run(async () => finish(await api.setFlags(unique, flags)));
  };

  const remove = async (ids: number[], permanent = false) => {
    if (ids.length === 0) return;
    if (permanent) {
      const yes = await ask(`彻底删除这 ${ids.length} 封邮件？删除后无法恢复。`, {
        title: "彻底删除",
        kind: "warning",
        okLabel: "删除",
        cancelLabel: "取消",
      });
      if (!yes) return;
    }
    clearSelectionFor(ids);
    await run(async () => finish(await api.deleteMessages([...new Set(ids)], permanent)));
  };

  const move = async (ids: number[], toFolderId: number) => {
    if (ids.length === 0) return;
    clearSelectionFor(ids);
    await run(async () => finish(await api.moveMessages([...new Set(ids)], toFolderId)));
  };

  const setLocalFolders = async (ids: number[], folderId: number, add: boolean) => {
    if (ids.length === 0) return;
    await run(async () => {
      const r = await api.setLocalFolders([...new Set(ids)], folderId, add);
      await refreshLists(qc);
      pushToast({ kind: "success", text: add ? `已加入本地文件夹（${r.affected} 封）` : `已移出本地文件夹（${r.affected} 封）` });
      if (!add && useUi.getState().selection.localFolderId === folderId) {
        useUi.getState().clearSelected();
      }
    });
  };

  return { setFlags, remove, move, setLocalFolders };
}

export const useSendMail = () => {
  const qc = useQueryClient();
  const pushToast = useUi((s) => s.pushToast);
  return useMutation({
    mutationFn: (req: SendRequest) => api.send(req),
    onSuccess: async (r) => {
      // 写信是独立窗口：发完收起窗口，让所有窗口的列表刷新
      await refreshLists(qc);
      pushToast({ kind: "success", text: "已发送", detail: r.warning ?? undefined });
      await finishCompose();
    },
    onError: toastError,
  });
};

export const useSaveContact = () => {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.saveContact,
    onSuccess: () => qc.invalidateQueries({ queryKey: ["contacts"] }),
    onError: toastError,
  });
};

export const useDeleteContact = () => {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: api.deleteContact,
    onSuccess: () => qc.invalidateQueries({ queryKey: ["contacts"] }),
    onError: toastError,
  });
};

export const useContacts = (search: string, source: string) =>
  useQuery({
    queryKey: ["contacts", search, source],
    queryFn: () => api.contacts({ search: search || undefined, source: source || undefined }),
    staleTime: 5_000,
  });

export const useContactCounts = () => useQuery({ queryKey: ["contacts", "counts"], queryFn: api.contactCounts });

/** 停用/启用联系人：停用后写信联想不再带出 */
export const useSetContactEnabled = () => {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, enabled }: { id: number; enabled: boolean }) => api.setContactEnabled(id, enabled),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["contacts"] }),
    onError: toastError,
  });
};

/** 现有的全部分组：编辑联系人时下拉选用 */
export const useContactGroups = () =>
  useQuery({
    queryKey: ["contacts", "groups"],
    queryFn: async () => {
      const all = await api.contacts({});
      return [...new Set(all.map((c) => c.group).filter((g) => g.trim()))];
    },
    staleTime: 60_000,
  });

// ---------- 邮件组 ----------

export const useGroups = () => useQuery({ queryKey: ["groups"], queryFn: api.groups, staleTime: 60_000 });

export const useSaveGroup = () => {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (g: MailGroupInput) => api.saveGroup(g),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["groups"] }),
    onError: toastError,
  });
};

export const useDeleteGroup = () => {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => api.deleteGroup(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["groups"] }),
    onError: toastError,
  });
};

export const useStats = (days: number, accountId?: string) =>
  useQuery({
    queryKey: ["stats", days, accountId ?? "all"],
    queryFn: () => api.stats(days, accountId),
    staleTime: 60_000,
  });

/** 通讯录联想：输入停一下再去查 */
export function useSuggestions(text: string) {
  const q = useDebounced(text.trim(), 120);
  return useQuery({
    queryKey: ["suggest", q],
    queryFn: () => api.suggest(q),
    enabled: q.length > 0,
    staleTime: 30_000,
  });
}

export { refreshLists, refreshStats };
