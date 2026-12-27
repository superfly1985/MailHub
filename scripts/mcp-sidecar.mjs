// Tauri 把 target/release/mailhub-mcp.exe 和 mailhub-onboard.exe 当资源打包，这两个文件必须一直存在。
//   node scripts/mcp-sidecar.mjs dev    开发：缺了才编一次 release（慢），再把 debug 版编到最新（快）
//   node scripts/mcp-sidecar.mjs build  打包：编 release
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const mode = process.argv[2] ?? "dev";
const suffix = process.platform === "win32" ? ".exe" : "";
const packages = ["mailhub-mcp", "mailhub-onboard"];

function build(pkg, ...args) {
  const r = spawnSync("cargo", ["build", "-p", pkg, ...args], { cwd: root, stdio: "inherit" });
  if (r.status !== 0) process.exit(r.status ?? 1);
}

for (const pkg of packages) {
  const release = join(root, "target", "release", `${pkg}${suffix}`);
  if (mode === "build" || !existsSync(release)) build(pkg, "--release");
  if (mode === "dev") build(pkg);
}
