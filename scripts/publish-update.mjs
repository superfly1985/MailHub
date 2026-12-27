// 发版发布脚本：版本号对齐 → 构建签名安装包 → 上传自家服务器（latest.json / versions.json / .sha256）→ 发 GitHub Release → 双发门禁。
// 签名只用于 Tauri 自动更新协议（latest.json 里的 signature 字段）；接入/安装校验只用 SHA-256。
// versions.json 从 0.5.4 起逐版登记（版本、日期、SHA-256），/docs 页动态渲染它。
// 前置：release.py 已经写好 VERSION / CHANGELOG 并打好 tag；签名密钥在本机
// C:\Users\<用户名>\.apikey\tauri-signing.env（TAURI_SIGNING_PRIVATE_KEY_PATH / TAURI_SIGNING_PRIVATE_KEY_PASSWORD）。
// 用法：node scripts/publish-update.mjs [--skip-build] [--skip-server] [--skip-github]

import { execSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";

const ROOT = path.resolve(import.meta.dirname, "..");
const VERSION_FILE = path.join(ROOT, "VERSION");
const CHANGELOG = path.join(ROOT, "CHANGELOG.md");
const CONF = path.join(ROOT, "src-tauri", "tauri.conf.json");
const PKG = path.join(ROOT, "package.json");
const WORKSPACE_CARGO = path.join(ROOT, "Cargo.toml");
const GH_REPO = "superfly1985/MailHub";
const SIGNING_ENV = path.join(os.homedir(), ".apikey", "tauri-signing.env");
// 服务器连接信息（IP/端口/SSH 密钥路径）不进仓库，放在同一份 tauri-signing.env 里
const envCfg = Object.fromEntries(
  fs
    .readFileSync(SIGNING_ENV, "utf8")
    .split("\n")
    .map((l) => l.match(/^([A-Z_]+)=(.*)$/))
    .filter(Boolean)
    .map((m) => [m[1], m[2]]),
);
const SERVER_HOST = envCfg.SERVER_HOST;
const SERVER_PORT = envCfg.SERVER_PORT ?? "22";
const SERVER_USER = envCfg.SERVER_USER ?? "root";
const SERVER_KEY = envCfg.SERVER_KEY;
const SERVER_DIR = envCfg.SERVER_DIR ?? "/srv/mailhub-downloads";
const SERVER_BASE = `https://${SERVER_HOST}/downloads`;
const GH_BASE = `https://github.com/${GH_REPO}/releases/download`;

const args = new Set(process.argv.slice(2));
const skip = (flag) => args.has(`--skip-${flag}`);

const sh = (cmd, opts = {}) =>
  execSync(cmd, { stdio: opts.quiet ? ["ignore", "pipe", "pipe"] : "inherit", cwd: ROOT, ...opts, encoding: "utf8" });

const die = (msg) => {
  console.error(`✗ ${msg}`);
  process.exit(1);
};

const fetchJson = async (url, timeoutMs = 20_000) => {
  const r = await fetch(url, { signal: AbortSignal.timeout(timeoutMs) });
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  return r.json();
};
const fetchText = async (url, timeoutMs = 20_000) => {
  const r = await fetch(url, { signal: AbortSignal.timeout(timeoutMs) });
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  return r.text();
};

// ---------- 1. 版本号对齐：以 VERSION 为准，同步到 conf / package.json / workspace Cargo ----------

const version = fs.readFileSync(VERSION_FILE, "utf8").trim();
if (!/^\d+\.\d+\.\d+$/.test(version)) die(`VERSION 内容不对：${version}`);

const sync = (file, re, replace) => {
  const text = fs.readFileSync(file, "utf8");
  const next = text.replace(re, replace);
  if (next !== text) {
    fs.writeFileSync(file, next);
    console.log(`  已对齐 ${path.relative(ROOT, file)} → ${version}`);
  }
};
sync(CONF, /("version"\s*:\s*")[^"]+(")/, `$1${version}$2`);
sync(PKG, /("version"\s*:\s*")[^"]+(")/, `$1${version}$2`);
sync(WORKSPACE_CARGO, /^(version\s*=\s*")[^"]+(")/m, `$1${version}$2`);
// 对齐完自动提交，否则下面的"工作树干净"检查会卡住自己
const aligned = sh("git status --porcelain", { quiet: true }).trim();
if (aligned) {
  sh(`git add -A && git commit -m "发版版本号对齐 ${version}"`, { quiet: true });
  sh("git push origin main", { quiet: true });
  console.log(`  版本号对齐已提交并推送`);
}

// ---------- 2. 前置检查：干净的工作树、tag 已打、密钥在 ----------

const branch = sh("git branch --show-current", { quiet: true }).trim();
if (branch !== "main") die(`当前分支是 ${branch}，发版要在 main 上`);
const dirty = sh("git status --porcelain", { quiet: true }).trim();
if (dirty) die("工作树不干净，先提交：\n" + dirty);

if (!skip("build") && !fs.existsSync(SIGNING_ENV)) die(`找不到签名密钥配置 ${SIGNING_ENV}（TAURI_SIGNING_PRIVATE_KEY_PATH / TAURI_SIGNING_PRIVATE_KEY_PASSWORD）`);
if (!skip("server") && (!SERVER_HOST || !SERVER_KEY)) die(`tauri-signing.env 里缺 SERVER_HOST / SERVER_KEY`);
const tag = `v${version}`;
try {
  sh(`git rev-parse ${tag}`, { quiet: true });
} catch {
  die(`tag ${tag} 不存在，先跑 release.py`);
}
console.log(`发版 ${tag}，分支 main，工作树干净`);

// ---------- 3. 构建（带签名），产物在 target/release/bundle/nsis/ ----------

if (!skip("build")) {
  const envText = fs.readFileSync(SIGNING_ENV, "utf8");
  for (const line of envText.split("\n")) {
    const m = line.match(/^([A-Z_]+)=(.*)$/);
    if (m) process.env[m[1]] = m[2];
  }
  // build 命令认 TAURI_SIGNING_PRIVATE_KEY，且要密钥本体（传路径会被当 base64 内容解码而报错）；
  // env 文件里存的是密钥路径，这里读成内容
  const keyPath = process.env.TAURI_SIGNING_PRIVATE_KEY_PATH ?? process.env.TAURI_SIGNING_PRIVATE_KEY;
  if (!keyPath || !process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD) die("签名密钥没配齐，检查 tauri-signing.env");
  process.env.TAURI_SIGNING_PRIVATE_KEY = fs.readFileSync(keyPath, "utf8");
  sh("pnpm tauri build");
}

const bundleDir = path.join(ROOT, "target", "release", "bundle", "nsis");
// v2 的 NSIS 更新产物就是安装包本体 + .sig（没有 zip），升级和人手装用同一个文件
const setup = path.join(bundleDir, `MailHub_${version}_x64-setup.exe`);
const setupSig = `${setup}.sig`;
for (const f of [setup, setupSig]) if (!fs.existsSync(f)) die(`构建产物缺失：${f}`);

// ---------- 5. latest.json：服务器版和 GitHub 版各一份（url 不同） ----------

const notes = (() => {
  const text = fs.readFileSync(CHANGELOG, "utf8");
  const lines = text.split("\n");
  const start = lines.findIndex((l) => l.startsWith(`## [${version}]`));
  if (start < 0) die(`CHANGELOG 里找不到 ${version} 的段落`);
  const out = [];
  for (let i = start + 1; i < lines.length; i++) {
    if (lines[i].startsWith("## [")) break;
    out.push(lines[i]);
  }
  return out.join("\n").trim();
})();

const pubDate = new Date().toISOString();
const signature = fs.readFileSync(setupSig, "utf8").trim();
const sha256 = crypto.createHash("sha256").update(fs.readFileSync(setup)).digest("hex");
const setupName = path.basename(setup);
const checksumFile = `${setup}.sha256`;
fs.writeFileSync(checksumFile, `${sha256}  ${setupName}\n`, "ascii");
const mkManifest = (urlBase) =>
  JSON.stringify(
    {
      version,
      pub_date: pubDate,
      notes,
      platforms: { "windows-x86_64": { signature, sha256, url: `${urlBase}/${setupName}` } },
    },
    null,
    2,
  );
const serverManifest = mkManifest(SERVER_BASE);
const ghManifest = mkManifest(`${GH_BASE}/${tag}`);

// ---------- 6. 上传服务器 + 发 GitHub Release ----------

if (!skip("server")) {
  const localManifest = path.join(bundleDir, "latest.json");
  fs.writeFileSync(localManifest, serverManifest);
  // versions.json：历史版本登记表，从 0.5.4 起逐版追加；/docs 页动态渲染这张表
  const versionsFile = path.join(bundleDir, "versions.json");
  let versions;
  try {
    versions = await fetchJson(`${SERVER_BASE}/versions.json`);
    if (!Array.isArray(versions.versions)) throw new Error("格式不对");
  } catch {
    versions = { versions: [] };
  }
  versions.generated = new Date().toISOString();
  versions.versions = versions.versions.filter((v) => v.version !== version);
  versions.versions.push({
    version,
    pub_date: pubDate,
    platforms: { "windows-x86_64": { url: `${SERVER_BASE}/${setupName}`, sha256 } },
  });
  fs.writeFileSync(versionsFile, JSON.stringify(versions, null, 2) + "\n");
  // .sig 不上传：签名已内嵌在 latest.json 的 signature 字段里，单独的 .sig 文件只会
  // 诱导 Agent 去折腾 minisign（0.5.4 测试报告 P2-3）
  sh(`scp -i "${SERVER_KEY}" -P ${SERVER_PORT} "${setup}" "${checksumFile}" "${localManifest}" "${versionsFile}" ${SERVER_USER}@${SERVER_HOST}:${SERVER_DIR}/`, { quiet: true });
  sh(`ssh -i "${SERVER_KEY}" -p ${SERVER_PORT} ${SERVER_USER}@${SERVER_HOST} "chmod 644 ${SERVER_DIR}/*"`, { quiet: true });
  console.log(`已上传 ${SERVER_BASE}/${setupName}、SHA-256、latest.json 和 versions.json`);
  console.log(`安装包 SHA-256：${sha256}（latest.json 与 ${path.basename(checksumFile)} 均已登记）`);
}

if (!skip("github")) {
  const ghManifestFile = path.join(bundleDir, "latest-gh.json");
  fs.writeFileSync(ghManifestFile, ghManifest);
  // 没有就建（描述用 CHANGELOG 段落），已存在就只补传资产（幂等重跑）
  try {
    sh(`gh release view ${tag} --repo ${GH_REPO}`, { quiet: true });
  } catch {
    const notesFile = path.join(os.tmpdir(), `mailhub-release-notes-${version}.md`);
    fs.writeFileSync(notesFile, notes);
    sh(`gh release create ${tag} --repo ${GH_REPO} --title "MailHub ${tag}" --notes-file "${notesFile}"`);
  }
  sh(`gh release upload ${tag} "${setup}" "${checksumFile}" --clobber --repo ${GH_REPO}`);
  // GitHub 兜底源要求 latest.json 在 release 资产里就叫 latest.json
  const latestAsset = path.join(bundleDir, "latest.json");
  fs.writeFileSync(latestAsset, ghManifest);
  sh(`gh release upload ${tag} "${latestAsset}" --clobber --repo ${GH_REPO}`);
  console.log(`GitHub Release ${tag} 已就绪（兜底源 ${GH_BASE}/${tag}/${setupName}）`);
}

// ---------- 7. 双发门禁：两个渠道 + 官网页面逐项核对，任何一项不对都算没发完 ----------
// 0.5.4 的教训：/docs 页的版本和哈希是手写的，发版时忘了同步，读页面的 Agent 拿到旧
// 哈希按规则只能停在核对一步。现在页面由服务端动态生成，这里再机械地验一遍双渠道。

console.log("\n双发门禁：核对主源、官网页面" + (skip("github") ? "" : "与 GitHub 兜底源") + "……");
const problems = [];
const check = async (name, fn) => {
  try {
    await fn();
    console.log(`  ✓ ${name}`);
  } catch (e) {
    problems.push(`${name}：${e.message}`);
    console.log(`  ✗ ${name}：${e.message}`);
  }
};

await check("主源 latest.json（版本 / SHA-256 / 下载地址）", async () => {
  const m = await fetchJson(`${SERVER_BASE}/latest.json`);
  if (m.version !== version) throw new Error(`版本是 ${m.version}，应为 ${version}`);
  const p = m.platforms?.["windows-x86_64"];
  if (p?.sha256 !== sha256) throw new Error("SHA-256 与本地构建不一致");
  if (p?.url !== `${SERVER_BASE}/${setupName}`) throw new Error(`url 应为 ${SERVER_BASE}/${setupName}`);
});
await check("主源 .sha256 校验文件", async () => {
  const t = await fetchText(`${SERVER_BASE}/${setupName}.sha256`);
  if (!t.trim().startsWith(sha256)) throw new Error("内容与本地构建不一致");
});
await check("主源 versions.json 已登记本版本", async () => {
  const v = await fetchJson(`${SERVER_BASE}/versions.json`);
  if (!v.versions?.some((x) => x.version === version)) throw new Error("versions 里没有本版本条目");
});
await check("官网 /docs 页显示本版本和 SHA-256", async () => {
  const html = await fetchText(`https://${SERVER_HOST}/docs`);
  if (!html.startsWith("<!DOCTYPE html>")) throw new Error("页面不是合法 XHTML 开头（doctype 必须大写，浏览器按 XML 解析会报错）");
  if (!html.includes('xmlns="http://www.w3.org/1999/xhtml"')) throw new Error("根元素缺 xhtml 命名空间，浏览器会显示 XML 节点树而不是网页");
  if (!html.includes(`v${version}`)) throw new Error("页面上没有当前版本号（backupd 未部署或没重启？）");
  if (!html.includes(sha256)) throw new Error("页面上没有当前 SHA-256");
});
if (!skip("github")) {
  await check("GitHub 兜底源 latest.json 与 .sha256", async () => {
    const gh = await fetchJson(`${GH_BASE}/${tag}/latest.json`);
    if (gh.version !== version) throw new Error(`GitHub latest.json 版本是 ${gh.version}`);
    if (gh.platforms?.["windows-x86_64"]?.sha256 !== sha256) throw new Error("GitHub latest.json 的 SHA-256 不一致");
    const ghSum = await fetchText(`${GH_BASE}/${tag}/${setupName}.sha256`);
    if (!ghSum.trim().startsWith(sha256)) throw new Error("GitHub .sha256 与本地构建不一致");
  });
}
if (problems.length) {
  die(`双发门禁未通过（${problems.length} 项）：\n  - ${problems.join("\n  - ")}`);
}

console.log(`\n✓ ${version} 发布完成，双发门禁全过。主源 ${SERVER_BASE}/latest.json，兜底 GitHub Release。`);
console.log("  验证：装旧版机器上打开 设置 → 通用 → 更新 → 检查更新。");
