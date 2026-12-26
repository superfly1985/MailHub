// 界面偏好：分割线位置、正文字号、下载目录这类记住即可的小状态，放 localStorage。
// 主窗口和独立窗口同源共享，改了就全局生效。

const PREFIX = "mailhub:";

export function loadPref<T>(key: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(PREFIX + key);
    return raw === null ? fallback : (JSON.parse(raw) as T);
  } catch {
    return fallback;
  }
}

export function savePref(key: string, value: unknown) {
  try {
    localStorage.setItem(PREFIX + key, JSON.stringify(value));
  } catch {
    // 存不下就算了（隐身模式之类），功能不受影响
  }
}

export function removePref(key: string) {
  try {
    localStorage.removeItem(PREFIX + key);
  } catch {
    // 同上
  }
}
