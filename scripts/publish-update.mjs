// 发版发布脚本：版本号对齐 → 构建签名安装包 → 验签 → 上传自家服务器 → 发 GitHub Release。
// 前置：release.py 已经写好 VERSION / CHANGELOG 并打好 tag；签名密钥在本机
// C:\Users\<用户名>\.apikey\tauri-signing.env（TAURI_SIGNING_PRIVATE_KEY_PATH / TAURI_SIGNING_PRIVATE_KEY_PASSWORD）。
// 用法：node scripts/publish-update.mjs [--skip-build] [--skip-server] [--skip-github]

import { execSync, spawnSync } from "node:child_process";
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

// ---------- 4. 验签：公钥（tauri.conf.json 里的那份）必须能验过安装包的签名 ----------

const conf = JSON.parse(fs.readFileSync(CONF, "utf8"));
const pubkeyFile = path.join(os.tmpdir(), `mailhub-pubkey-${version}.txt`);
fs.writeFileSync(pubkeyFile, conf.plugins.updater.pubkey);
// CLI 没有 verify 子命令，用本仓库的 node 实现（先拿官方工具签的样例自证过）
const vr = spawnSync("node", [path.join(ROOT, "scripts", "verify-update-sig.mjs"), pubkeyFile, setup, setupSig], {
  cwd: ROOT,
  encoding: "utf8",
});
if (vr.status !== 0) die(`验签失败，更新包不可用：\n${vr.stderr || vr.stdout}`);
console.log("签名验证通过");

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
const setupName = path.basename(setup);
const mkManifest = (urlBase) =>
  JSON.stringify(
    {
      version,
      pub_date: pubDate,
      notes,
      platforms: { "windows-x86_64": { signature, url: `${urlBase}/${setupName}` } },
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
  sh(`scp -i "${SERVER_KEY}" -P ${SERVER_PORT} "${setup}" "${setupSig}" "${localManifest}" ${SERVER_USER}@${SERVER_HOST}:${SERVER_DIR}/`, { quiet: true });
  sh(`ssh -i "${SERVER_KEY}" -p ${SERVER_PORT} ${SERVER_USER}@${SERVER_HOST} "chmod 644 ${SERVER_DIR}/*"`, { quiet: true });
  console.log(`已上传 ${SERVER_BASE}/${setupName} 和 latest.json`);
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
  sh(`gh release upload ${tag} "${setup}" "${setupSig}" --clobber --repo ${GH_REPO}`);
  // GitHub 兜底源要求 latest.json 在 release 资产里就叫 latest.json
  const latestAsset = path.join(bundleDir, "latest.json");
  fs.writeFileSync(latestAsset, ghManifest);
  sh(`gh release upload ${tag} "${latestAsset}" --clobber --repo ${GH_REPO}`);
  console.log(`GitHub Release ${tag} 已就绪（兜底源 ${GH_BASE}/${tag}/${setupName}）`);
}

console.log(`\n✓ ${version} 发布完成。主源 ${SERVER_BASE}/latest.json，兜底 GitHub Release。`);
console.log("  验证：装旧版机器上打开 设置 → 通用 → 更新 → 检查更新。");
