import { readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const marker = "<!-- Z8_SHA256 -->";
const suffixes = [
  "macos-arm64.dmg", "macos-arm64.zip",
  "macos-x64.dmg", "macos-x64.zip",
  "windows-x64-setup.exe", "windows-x64.zip"
];

// Use GitHub's digest of each uploaded asset, after all three builders have finished.
export function finalizeRelease(release, repo, tag) {
  if (!/^v\d+\.\d+\.\d+$/.test(tag) || release.tag_name !== tag || release.draft !== true) {
    throw new Error("Expected the matching release draft");
  }
  const body = release.body || "";
  if (body.split(marker).length !== 2 || !body.includes("## 本次更新")) {
    throw new Error("Missing or duplicate checksum placeholder in release notes");
  }

  const files = release.assets.filter(({ name }) => name !== "latest.json");
  const names = suffixes.map((suffix) => `Z8Codex-${tag.slice(1)}-${suffix}`);
  if (files.length !== names.length) throw new Error("Unexpected number of release files");
  const base = `https://github.com/${repo}/releases`;
  const assets = names.map((name) => {
    const file = files.find((item) => item.name === name);
    if (!file || file.state !== "uploaded" || !(file.size > 0) || !/^sha256:[0-9a-f]{64}$/.test(file.digest)) {
      throw new Error(`Missing or incomplete release asset or SHA-256: ${name}`);
    }
    return { name, url: `${base}/download/${tag}/${name}`, sha256: file.digest.slice(7) };
  });
  const section = [
    "## 文件校验（SHA-256）",
    "",
    "**Mac** 按 Command + 空格，搜索并打开「终端」。输入 \`shasum -a 256\` 后按一下空格键，把下载的 DMG 或 ZIP 拖进终端，再按回车。",
    "",
    "**Windows** 打开 PowerShell，输入 \`Get-FileHash -Algorithm SHA256\` 后按一下空格键，把下载文件的完整路径用双引号括起来填在后面，再按回车。",
    "",
    "找到下表中与下载文件同名的一行，核对全部 64 位字符（不区分大小写）。不一致请停止安装。校验一致只说明文件与发布版本相符。",
    "",
    "| 文件名 | SHA-256 |",
    "| --- | --- |",
    ...assets.map(({ name, sha256 }) => `| \`${name}\` | \`${sha256}\` |`)
  ].join("\n");
  return { version: tag, url: `${base}/tag/${tag}`, body: body.replace(marker, section), assets };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const release = JSON.parse(readFileSync("release.json", "utf8"));
  const latest = finalizeRelease(release, process.env.REPO, process.env.TAG);
  writeFileSync("release-notes.md", latest.body);
  writeFileSync("latest.json", JSON.stringify(latest, null, 2) + "\n");
}
