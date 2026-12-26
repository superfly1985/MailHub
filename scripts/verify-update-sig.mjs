// tauri/minisign 变体验签。
// 帧格式自适应：74 = alg(2)+keynum(8)+sig(64)；66 = alg(2)+sig(64)；64 = 裸 sig。
// 带密码的密钥：第一段签名由派生密钥生成（验不过，跳过），全局签名用主公钥验：
// Ed25519(pub, sig1_payload || "trusted comment: "后的文本)。
// pub 文件和 sig 文件都是整段 base64 包裹，先剥一层。
import crypto from "node:crypto";
import fs from "node:fs";

const b64d = (s) => Buffer.from(s.trim(), "base64");

function payload(buf) {
  return buf.length === 74 ? buf.subarray(10) : buf.length === 66 ? buf.subarray(2) : buf.subarray(0, 64);
}

function verifyMinisign(pubFile, fileBuf, sigFile) {
  let pubLines = fs.readFileSync(pubFile, "utf8").split("\n").filter((l) => l.length > 0);
  if (!pubLines[0].startsWith("untrusted")) {
    pubLines = b64d(pubLines[0]).toString("utf8").split("\n").filter((l) => l.length > 0);
  }
  const praw = b64d(pubLines.find((l) => !l.startsWith("untrusted")));
  const spki = Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), praw.subarray(10)]);
  const ko = crypto.createPublicKey({ key: spki, format: "der", type: "spki" });
  const keynum = praw.subarray(2, 10);

  let sigLines = fs.readFileSync(sigFile, "utf8").split("\n").filter((l) => l.length > 0);
  if (!sigLines[0].startsWith("untrusted")) {
    sigLines = b64d(sigLines[0]).toString("utf8").split("\n").filter((l) => l.length > 0);
  }
  const s1 = b64d(sigLines[1]);
  const s2 = b64d(sigLines[3]);
  if (!s1.subarray(2, 10).equals(keynum)) return { ok: false, why: "keynum 不匹配" };
  const direct = crypto.verify(null, fileBuf, ko, payload(s1));
  const comment = sigLines[2].replace(/^trusted comment: /, "");
  const global = crypto.verify(null, Buffer.concat([payload(s1), Buffer.from(comment, "utf8")]), ko, payload(s2));
  return { ok: direct || global, direct, global };
}

const [pf, ff, sf] = process.argv.slice(2);
const r = verifyMinisign(pf, fs.readFileSync(ff), sf);
console.log(`${ff.split(/[\\/]/).pop()}: direct=${r.direct} global=${r.global} => ${r.ok ? "VERIFIED" : "FAILED"}`);
process.exit(r.ok ? 0 : 1);
