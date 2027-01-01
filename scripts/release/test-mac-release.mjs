import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { finalizeRelease } from "./finalize-release.mjs";

const tag = "v1.2.3";
const repo = "sample/project";
function draft() {
  const suffixes = [
    "windows-x64-setup.exe", "windows-x64.zip", "macos-x64.dmg",
    "macos-x64.zip", "macos-arm64.dmg", "macos-arm64.zip"
  ];
  return {
    draft: true, tag_name: tag,
    body: "## 本次更新\n\n- 安装说明\n\n## 安装包\n\n<!-- Z8_SHA256 -->\n\n## 完整变更",
    assets: suffixes.map((suffix, i) => ({
      name: `Z8Codex-1.2.3-${suffix}`, state: "uploaded", size: 1024,
      digest: "sha256:" + String(i).repeat(64)
    }))
  };
}

test("published links and checksums match the draft by name even on retry", () => {
  const release = draft();
  release.assets.push({ name: "latest.json" });
  const result = finalizeRelease(release, repo, tag);
  assert.equal(result.version, tag);
  assert.equal(result.url, `https://github.com/${repo}/releases/tag/${tag}`);
  assert.equal(result.assets.length, 6);
  assert.ok(!result.body.includes("<!--"));
  assert.ok(result.body.endsWith("## 完整变更"));
  for (const { name, url, sha256 } of result.assets) {
    assert.equal(url, `https://github.com/${repo}/releases/download/${tag}/${name}`);
    assert.equal(release.assets.find((a) => a.name === name).digest, "sha256:" + sha256);
    assert.ok(result.body.includes(`| \`${name}\` | \`${sha256}\` |`));
  }
});

test("refuse incomplete, mismatched, duplicate or unexpected assets", () => {
  for (const change of [
    (a) => a.pop(), (a) => a.push({ name: "other.zip" }), (a) => a[0] = a[1],
    (a) => a[0].name = "Z8Codex-1.2.2-windows-x64-setup.exe",
    (a) => a[0].state = "new", (a) => a[0].size = 0,
    (a) => delete a[0].digest, (a) => a[0].digest = "sha256:123"
  ]) {
    const release = draft();
    change(release.assets);
    assert.throws(() => finalizeRelease(release, repo, tag), /asset|release files/);
  }
});

test("refuse published releases, wrong tags and invalid release notes", () => {
  for (const patch of [{ draft: false }, { tag_name: "v1.2.2" }, { body: "## 本次更新" },
    { body: draft().body.repeat(2) }]) {
    assert.throws(() => finalizeRelease({ ...draft(), ...patch }, repo, tag), /draft|placeholder/);
  }
});

test("both Mac packages include readable help and first-open guidance", () => {
  const read = (relative) => readFileSync(new URL("../../" + relative, import.meta.url), "utf8");
  assert.ok(read("scripts/installer/macos/package-dmg.sh").includes('"$STAGE/安装必读.txt"'));
  assert.ok(read(".github/workflows/release-assets.yml").includes('cp "dist/macos/stage/安装必读.txt" "$ZIP_ROOT/"'));
  for (const path of ["README.md", "assets/installer/macos/dmg-background.svg",
    "assets/installer/macos/first-open.txt", "scripts/release/generate-release-notes.mjs"]) {
    const content = read(path);
    for (const word of ["Z8 Codex 管理工具", "Apple 无法验证", "完成", "隐私与安全性", "仍要打开", "停止安装"]) {
      assert.ok(content.includes(word), `${path} is missing ${word}`);
    }
    assert.doesNotMatch(content, /spctl\s+--|xattr\s+-/);
  }
});
