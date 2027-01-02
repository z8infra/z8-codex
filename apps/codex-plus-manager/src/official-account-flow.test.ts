import test from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { AccountCard, Meter } from "./AccountHub";
import { LoginFlow, period, visibleAccounts, type Accounts, type OfficialAccount, type official } from "./official-account-flow";

const personal: OfficialAccount = {
  id: "personal", note: "个人", email: "user@example.invalid", plan: "plus", workspace: "Personal",
  limits: [{ minutes: 300, remaining: 60, reset: 1745251247 }], pinned: false, local: false, expired: false, updated: null,
};
const work = { ...personal, id: "office", note: "工作", pinned: true, workspace: "Studio" };
const data: Accounts = { accounts: [personal, work], selected: "personal", running: false };
const prompt = { ticket: "request-id", code: null, verification: null };

test("account list keeps selected first, searches workspace, email and notes without mutating state", () => {
  assert.deepEqual(visibleAccounts(data, ""), [personal, work]);
  assert.deepEqual(visibleAccounts({ ...data, selected: null }, ""), [work, personal]);
  for (const term of ["工作", "studio"]) assert.deepEqual(visibleAccounts(data, term), [work]);
  assert.equal(visibleAccounts(data, "USER@").length, 2);
  assert.equal(data.accounts[0], personal);
});

test("server windows do not imply fixed weekly or five-hour quotas", () => {
  assert.equal(period(300), "5 小时剩余");
  assert.equal(period(10080), "每周剩余");
  assert.equal(period(15), "15 分钟剩余");
  assert.equal(period(null), "剩余额度");
  const markup = renderToStaticMarkup(createElement(Meter, { quota: { minutes: 60, remaining: 8.2, reset: null } }));
  assert.match(markup, /data-tone="low"/);
  assert.doesNotMatch(markup, /重置|每周/);
});

test("account cards distinguish active, selected, other and expired", () => {
  const render = (a: OfficialAccount, current: boolean, running = false) => renderToStaticMarkup(createElement(AccountCard, {
    a, current, running, busy: false, choose() {}, change() {}, refresh() {}, pin() {},
  }));
  assert.match(render(personal, true), /已选用.*启动 Codex/);
  assert.match(render(personal, true, true), /使用中.*重启 Codex/);
  assert.match(render(work, false), /Studio.*切换并启动/);
  assert.match(render({ ...work, expired: true }, false), /需授权.*重新授权/);
  assert.doesNotMatch(render({ ...work, expired: true }, false), /<progress/);
  assert.match(render({ ...personal, limits: [] }, false), /暂不可用/);
});

test("browser approval only adds a card, without requesting a switch", async () => {
  const sent: string[] = [];
  const request = (async ({ action }: { action: string }) => {
    sent.push(action);
    return action === "begin" ? prompt : sent.length < 3 ? null : data;
  }) as typeof official;
  const result = await new LoginFlow(request, async () => {}).run(false, undefined, p => assert.equal(p.ticket, prompt.ticket));
  assert.equal(result?.selected, "personal");
  assert.deepEqual(sent, ["begin", "poll", "poll"]);
});

test("cancellation also cancels a late pending device login", async () => {
  const sent: unknown[] = [];
  const flow = new LoginFlow((async req => { sent.push(req); return prompt; }) as typeof official);
  const result = flow.run(true, "office", () => assert.fail("cancelled view must stay closed"));
  await flow.cancel();
  assert.equal(await result, null);
  assert.deepEqual(sent, [{ action: "begin", device: true, replace: "office" }, { action: "cancel", ticket: prompt.ticket }]);
});

test("cancel during device-code wait never starts a further poll", async () => {
  const sent: string[] = [];
  const flow = new LoginFlow((async req => { sent.push(req.action); return prompt; }) as typeof official, async () => { await flow.cancel(); });
  assert.equal(await flow.run(true, undefined, () => {}), null);
  assert.deepEqual(sent, ["begin", "cancel"]);
});

test("a failed poll closes only the matching attempt and never chooses a profile", async () => {
  const actions: string[] = [];
  const flow = new LoginFlow((async req => {
    actions.push(req.action);
    if (req.action === "poll") throw new Error("lost connection");
    return prompt;
  }) as typeof official, async () => {});
  await assert.rejects(() => flow.run(false, undefined, () => {}), /lost connection/);
  assert.deepEqual(actions, ["begin", "poll", "cancel"]);
});

test("Z8 keys saved during official mode still pass through API health checks", async () => {
  const { readFile } = await import("node:fs/promises");
  const panel = await readFile(new URL("./Z8AccountPanel.tsx", import.meta.url), "utf8");
  const apply = panel.slice(panel.indexOf("const handleApply ="), panel.indexOf("const handleLaunch ="));
  assert.match(apply, /setProviderAppliedKey\(keyId\)[\s\S]+handleCheck\(keyId\)/);
  assert.doesNotMatch(apply, /message\.includes\("启动时生效"\)/);
});
