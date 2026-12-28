// 和 src-tauri/src/commands.rs 的 classify_preview 保持一致：只有常见位图和纯文本在界面内预览。
// 其余类型（含 SVG、HTML、PDF、Office 文档）一律交给系统默认程序。

export type AttachmentPreviewKind = "image" | "text";

const IMAGE_MIME = new Map([
  ["image/png", "image/png"],
  ["image/jpeg", "image/jpeg"],
  ["image/gif", "image/gif"],
  ["image/webp", "image/webp"],
  ["image/bmp", "image/bmp"],
]);

const IMAGE_EXT = new Map([
  ["png", "image/png"],
  ["jpeg", "image/jpeg"],
  ["jpg", "image/jpeg"],
  ["gif", "image/gif"],
  ["webp", "image/webp"],
  ["bmp", "image/bmp"],
]);

const TEXT_MIME = new Map([
  ["text/plain", "text/plain"],
]);

const TEXT_EXT = new Map([
  ["txt", "text/plain"],
  ["md", "text/plain"],
  ["csv", "text/plain"],
  ["log", "text/plain"],
  ["ini", "text/plain"],
  ["conf", "text/plain"],
  ["toml", "text/plain"],
  ["yaml", "text/plain"],
  ["yml", "text/plain"],
  ["json", "application/json"],
  ["xml", "application/xml"],
]);

function normalizeMime(contentType: string): string {
  return (contentType.split(";")[0] ?? "").trim().toLowerCase();
}

function extensionOf(filename: string): string {
  const name = filename.split(/[\\/]/).pop() ?? filename;
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

/** 返回预览类型；不支持界面内预览时返回 null */
export function previewKind(filename: string, contentType: string): AttachmentPreviewKind | null {
  const mime = normalizeMime(contentType);
  const ext = extensionOf(filename);

  // 可带脚本的 SVG / HTML 明确排除，哪怕声明的类型看起来是图片或纯文本
  if (
    mime === "image/svg+xml" ||
    mime === "text/html" ||
    mime === "application/xhtml+xml" ||
    ext === "svg" ||
    ext === "html" ||
    ext === "htm" ||
    ext === "xhtml"
  ) {
    return null;
  }

  if (IMAGE_MIME.has(mime)) return "image";

  const mimeMissing = mime === "" || mime === "application/octet-stream";
  if (mimeMissing && IMAGE_EXT.has(ext)) return "image";

  if (TEXT_MIME.has(mime)) return "text";
  if (TEXT_EXT.has(ext)) return "text";
  return null;
}
