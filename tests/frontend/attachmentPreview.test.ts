import assert from "node:assert/strict";
import test from "node:test";

import { previewKind } from "../../src/lib/attachmentPreview.ts";

test("常见位图图片在界面内预览", () => {
  assert.equal(previewKind("photo.png", "image/png"), "image");
  assert.equal(previewKind("photo.JPG", "image/jpeg; charset=binary"), "image");
  assert.equal(previewKind("anim.gif", "image/gif"), "image");
  assert.equal(previewKind("pic.webp", "image/webp"), "image");
  assert.equal(previewKind("scan.bmp", "image/bmp"), "image");
  assert.equal(previewKind("无类型.png", "application/octet-stream"), "image");
  assert.equal(previewKind("no-mime.jpg", ""), "image");
});

test("纯文本和常见文本扩展名在界面内预览", () => {
  assert.equal(previewKind("notes.txt", "text/plain"), "text");
  assert.equal(previewKind("unknown", "text/plain; charset=utf-8"), "text");
  for (const name of ["a.md", "a.csv", "a.log", "a.json", "a.xml", "a.yaml", "a.yml", "a.ini", "a.conf", "a.toml"]) {
    assert.equal(previewKind(name, "application/octet-stream"), "text", name);
  }
});

test("SVG、HTML、PDF、Office 等交给系统默认程序", () => {
  assert.equal(previewKind("logo.svg", "image/svg+xml"), null);
  assert.equal(previewKind("page.html", "text/html"), null);
  assert.equal(previewKind("page.HTM", "text/plain"), null);
  assert.equal(previewKind("fake.png", "text/html"), null);
  assert.equal(previewKind("doc.pdf", "application/pdf"), null);
  assert.equal(previewKind("report.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"), null);
  assert.equal(previewKind("sheet.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"), null);
  assert.equal(previewKind("archive.zip", "application/zip"), null);
  assert.equal(previewKind("pic.avif", "image/avif"), null);
});
