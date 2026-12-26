// 更新检查的全局状态：侧栏版本号红点和设置页的更新区块共用同一份，
// 避免两处各自发检查请求。
import { check, type Update } from "@tauri-apps/plugin-updater";
import { create } from "zustand";

export type UpdatePhase = "never" | "checking" | "latest" | "available" | "error";

type UpdateState = {
  phase: UpdatePhase;
  update: Update | null;
  error: string;
  /** silent：启动时的静默检查，失败退回 never 不打扰；手动检查失败才标 error */
  runCheck: (opts?: { silent?: boolean }) => Promise<void>;
};

export const useUpdate = create<UpdateState>((set, get) => ({
  phase: "never",
  update: null,
  error: "",
  runCheck: async (opts) => {
    const silent = opts?.silent ?? false;
    if (get().phase === "checking") return;
    set({ phase: "checking" });
    try {
      const found = await check();
      if (found) set({ phase: "available", update: found });
      else set({ phase: "latest", update: null });
    } catch (e) {
      set(silent ? { phase: "never", update: null, error: "" } : { phase: "error", update: null, error: e instanceof Error ? e.message : String(e) });
    }
  },
}));
