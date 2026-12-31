// 首次启动引导：还没有任何邮箱账号、用户打开主窗口时出现。
// 按需求把云端账号的注册/登录放在最前面（换电脑/重装后第一时间恢复数据），
// 添加邮箱账号和「先跳过」作为次选项，不把新用户卡在强制流程里。

import { useState } from "react";

import { CloudLoginModal, CloudRegisterModal } from "./CloudAuth";
import { Button, Modal } from "./ui";
import { api } from "../lib/api";
import { useUi } from "../lib/store";
import type { OnlineStatus } from "../lib/types";

export function Welcome({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [dialog, setDialog] = useState<"register" | "login" | null>(null);
  const [status, setStatus] = useState<OnlineStatus | null>(null);
  const openSettings = useUi((s) => s.openSettings);

  const start = (kind: "register" | "login") => {
    void api
      .onlineStatus()
      .then((s) => setStatus(s))
      .catch(() => setStatus(null))
      .finally(() => setDialog(kind));
  };

  if (!open) return null;

  return (
    <>
      {dialog === null && (
        <Modal open onClose={onClose} title="欢迎使用 MailHub" width="max-w-lg">
          <div className="space-y-5 p-6">
            <div className="text-[0.929rem] leading-relaxed text-fg-2">
              建议先注册一个云端备份账号：邮箱账号、授权码、通讯录和偏好会自动加密同步，换电脑或重装后登录同一账号就能找回。密码不出本机，服务器只存密文。
            </div>
            <div className="flex gap-2">
              <Button size="lg" variant="primary" className="flex-1" onClick={() => start("register")}>
                注册云端账号
              </Button>
              <Button size="lg" className="flex-1" onClick={() => start("login")}>
                登录已有账号
              </Button>
            </div>
            <div className="border-t border-line pt-4 text-[0.929rem] leading-relaxed text-fg-2">
              也可以先把邮箱用起来：
              <Button
                variant="ghost"
                className="text-accent-fg underline underline-offset-2"
                onClick={() => {
                  onClose();
                  openSettings("accounts");
                }}
              >
                添加邮箱账号
              </Button>
            </div>
            <div className="text-xs text-fg-3">
              都可以之后再弄：设置里随时能加邮箱、注册云端账号，开机自启默认打开（托盘里安静运行，设置里可改）。
            </div>
          </div>
        </Modal>
      )}
      {dialog === "register" && (
        <CloudRegisterModal
          inviteRequired={status?.invite_required === true}
          onClose={() => setDialog(null)}
          onDone={() => {
            setDialog(null);
            onClose();
          }}
        />
      )}
      {dialog === "login" && (
        <CloudLoginModal
          defaultUsername={status?.username ?? ""}
          inviteRequired={status?.invite_required === true}
          onClose={() => setDialog(null)}
          onDone={() => {
            setDialog(null);
            onClose();
          }}
        />
      )}
    </>
  );
}
