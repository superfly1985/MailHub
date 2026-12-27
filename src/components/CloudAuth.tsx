// 云端账号的注册/登录弹窗：设置里的"云端账号"页和首次启动引导（Welcome）共用。

import { useQueryClient } from "@tanstack/react-query";
import { ask } from "@tauri-apps/plugin-dialog";
import { useState } from "react";

import { Button, Field, Input, Modal } from "./ui";
import { api } from "../lib/api";
import { toastError, useUi } from "../lib/store";
import type { OnlineRegisterResult } from "../lib/types";

/** 注册：用户名 + 密码（加密用），成功后自动传第一份备份 */
export function CloudRegisterModal({ inviteRequired, onClose, onDone }: { inviteRequired: boolean; onClose: () => void; onDone: () => void }) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [repeat, setRepeat] = useState("");
  const [invite, setInvite] = useState("");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<OnlineRegisterResult | null>(null);
  const pushToast = useUi((s) => s.pushToast);

  const submit = async () => {
    const name = username.trim();
    if (name.length < 2) {
      pushToast({ kind: "warning", text: "用户名至少 2 位（字母、数字和 . _ - @）" });
      return;
    }
    if (password.length < 6) {
      pushToast({ kind: "warning", text: "密码至少 6 位，它保护着你的授权码" });
      return;
    }
    if (password !== repeat) {
      pushToast({ kind: "warning", text: "两次输入的密码不一样" });
      return;
    }
    setBusy(true);
    try {
      const r = await api.onlineRegister(name, password, invite || undefined);
      setResult(r);
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  if (result) {
    return (
      <Modal open onClose={onDone} title="注册成功" width="max-w-md">
        <div className="space-y-4 p-5">
          <div className="text-[0.929rem] leading-relaxed text-fg-2">
            云端账号 <b>{result.username}</b> 已创建，第一份备份
            {result.upload?.version ? (
              <span>已上传（v{result.upload.version}），</span>
            ) : (
              <span className="text-danger">暂时没传上去：{result.upload?.error}（稍后会自动重试）。</span>
            )}
            以后换电脑，用这个用户名和密码登录就能同步回来。
          </div>
          <div className="text-xs leading-relaxed text-fg-3">密码请记牢：它加密着云端备份，忘了就解不开了。</div>
        </div>
        <div className="mt-4 flex justify-end">
          <Button variant="primary" onClick={onDone}>
            完成
          </Button>
        </div>
      </Modal>
    );
  }

  return (
    <Modal
      open
      onClose={onClose}
      title="注册云端账号"
      width="max-w-md"
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button variant="primary" disabled={busy} onClick={() => void submit()}>
            {busy ? "注册中…" : "注册并开始备份"}
          </Button>
        </>
      }
    >
      <div className="space-y-4 p-5">
        <div className="text-[0.929rem] leading-relaxed text-fg-2">
          用户名在服务器上唯一；密码用来加密内容，只存在本机，服务器也看不到。两样都请记牢。
        </div>
        <Field label="用户名" hint="2-32 位，字母、数字和 . _ - @">
          <Input value={username} onChange={(e) => setUsername(e.target.value)} autoFocus placeholder="比如 fuly-backup" />
        </Field>
        <Field label="密码">
          <Input type="password" value={password} onChange={(e) => setPassword(e.target.value)} />
        </Field>
        <Field label="再输一遍">
          <Input type="password" value={repeat} onChange={(e) => setRepeat(e.target.value)} />
        </Field>
        {inviteRequired && (
          <Field label="邀请码" hint="这个备份服务开启了邀请制，向管理员要一个邀请码">
            <Input value={invite} onChange={(e) => setInvite(e.target.value)} />
          </Field>
        )}
      </div>
    </Modal>
  );
}

/** 登录已有账号（换电脑 / 会话过期）。成功后问一句要不要立刻恢复 */
export function CloudLoginModal({ defaultUsername, onClose, onDone }: { defaultUsername: string; onClose: () => void; onDone: () => void }) {
  const [username, setUsername] = useState(defaultUsername);
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const pushToast = useUi((s) => s.pushToast);
  const qc = useQueryClient();

  const submit = async () => {
    if (!username.trim() || !password) {
      pushToast({ kind: "warning", text: "用户名和密码都要填" });
      return;
    }
    setBusy(true);
    try {
      await api.onlineLogin(username.trim(), password);
      onDone();
      pushToast({ kind: "success", text: `已登录 ${username.trim()}，之后改动自动同步` });
      const yes = await ask("要现在把服务器上的备份恢复到这台电脑吗？两边的数据会合并，不会互相覆盖。", {
        title: "同步云端数据",
        okLabel: "恢复",
        cancelLabel: "先不用",
      });
      if (yes) {
        const r = await api.onlineRestore(password);
        await qc.invalidateQueries({ queryKey: ["accounts"] });
        await qc.invalidateQueries({ queryKey: ["settings"] });
        pushToast({ kind: "success", text: `恢复完成：账号 ${r.accounts} 个，新联系人 ${r.contacts_new} 位，邮件组新建 ${r.groups_new} 个` });
      }
    } catch (e) {
      toastError(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open
      onClose={onClose}
      title="登录云端账号"
      width="max-w-md"
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button variant="primary" disabled={busy} onClick={() => void submit()}>
            {busy ? "登录中…" : "登录"}
          </Button>
        </>
      }
    >
      <div className="space-y-4 p-5">
        <div className="text-[0.929rem] leading-relaxed text-fg-2">登录原来注册时用的用户名和密码，本机就会接入同一份云端备份。</div>
        <Field label="用户名">
          <Input value={username} onChange={(e) => setUsername(e.target.value)} autoFocus />
        </Field>
        <Field label="密码">
          <Input type="password" value={password} onChange={(e) => setPassword(e.target.value)} />
        </Field>
      </div>
    </Modal>
  );
}
