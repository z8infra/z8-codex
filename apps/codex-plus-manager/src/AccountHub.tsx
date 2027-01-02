import { useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowLeftRight, Check, ChevronLeft, ChevronRight, CircleAlert, Ellipsis, Globe, Monitor,
  Pin, Plus, RefreshCw, Rocket, Search, Smartphone, Users, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Z8AccountPanel } from "./Z8AccountPanel";
import { accountName, errorMessage, LoginFlow, official, period, visibleAccounts,
  type Accounts, type OfficialAccount as Account, type Prompt, type Quota } from "./official-account-flow";

type Props = {
  requireHost: () => Promise<boolean>;
  onApi: () => Promise<boolean | void>;
  onAuthenticated: () => void;
  onReset: () => Promise<boolean>;
  onClose: () => void;
};
type Modal =
  | { type: "add"; target?: Account }
  | { type: "waiting"; prompt?: Prompt }
  | { type: "rename" | "remove"; target: Account }
  | { type: "choose"; target: Account; only: boolean; running: boolean };

const pageSize = 4;
const empty: Accounts = { accounts: [], running: false, selected: null };
const time = (seconds: number) => new Date(seconds * 1000).toLocaleString("zh-CN",
  { month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hour12: false });

function Sheet({ title, children, close }: { title: string; children: ReactNode; close: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);
  return <dialog className="oa-sheet" ref={ref} aria-labelledby="oa-title"
    onCancel={e => { e.preventDefault(); close(); }}>
    <header><h2 id="oa-title">{title}</h2><button type="button" aria-label="关闭" onClick={close}><X /></button></header>
    {children}
  </dialog>;
}

export function Meter({ quota }: { quota: Quota }) {
  const value = Math.max(0, Math.min(100, quota.remaining));
  return <div className="oa-meter" data-tone={value < 20 ? "low" : value < 50 ? "mid" : "ok"}>
    <div><span>{period(quota.minutes)}</span><b>{Number(value.toFixed(1))}%</b></div>
    <progress max={100} value={value} aria-label={period(quota.minutes)} />
    {quota.reset && <small>{time(quota.reset)} 重置</small>}
  </div>;
}

type CardProps = {
  a: Account; current: boolean; running: boolean; busy: boolean;
  change: (m: Modal) => void;
  choose: (a: Account, only: boolean) => void;
  refresh: (a: Account) => void;
  pin: (a: Account) => void;
};

export function AccountCard({ a, current, running, busy, change, choose, refresh, pin }: CardProps) {
  const [menu, setMenu] = useState(false);
  const name = accountName(a);
  const reauth = () => change({ type: "add", target: a });
  const label = a.expired ? "重新授权" : current ? running ? "重启 Codex" : "启动 Codex" : "切换并启动";
  const more = (text: string, click: () => void, disabled = false) =>
    <button disabled={busy || disabled} type="button" onClick={() => { setMenu(false); click(); }}>{text}</button>;
  return <article className="oa-card" data-current={current} aria-label={name}>
    <header>
      <span className="oa-avatar">{Array.from(name)[0]?.toUpperCase()}</span>
      <div className="oa-identity">
        <div><strong title={name}>{name}</strong>{a.pinned && <Pin aria-label="已置顶" />}
          {a.plan !== "unknown" && <span className="oa-plan">{a.plan.toUpperCase()}</span>}</div>
        <small title={a.email}>{[a.email, a.workspace, a.local ? "本机关联" : ""].filter(Boolean).join(" · ")}</small>
      </div>
      {a.expired ? <span className="oa-warning"><CircleAlert />需授权</span>
        : current && <span className="oa-active"><Check />{running ? "使用中" : "已选用"}</span>}
    </header>
    <section className="oa-meters">
      {a.expired ? <p>登录已失效，请重新授权后继续。</p>
        : a.limits.length ? a.limits.map((q, i) => <Meter quota={q} key={i} />)
          : <p>官方额度暂不可用，可稍后刷新。</p>}
    </section>
    <footer>
      <button className="oa-time" disabled={busy || a.expired} aria-label={"刷新" + name + "额度"}
        onClick={() => refresh(a)}><RefreshCw />{a.expired ? "额度不可用" : a.updated ? "更新于 " + time(a.updated) : "刷新额度"}</button>
      <Button variant={current ? "default" : "outline"} disabled={busy}
        onClick={() => a.expired ? reauth() : choose(a, false)}>
        {current ? <Rocket /> : <ArrowLeftRight />}{label}
      </Button>
      <div className="oa-more" onBlur={e => { if (!e.currentTarget.contains(e.relatedTarget)) setMenu(false); }}
        onKeyDown={e => { if (e.key === "Escape") setMenu(false); }}>
        <Button disabled={busy} aria-expanded={menu} aria-label={name + "更多操作"} size="icon" variant="outline"
          onClick={() => setMenu(!menu)}><Ellipsis /></Button>
        {menu && <div className="oa-menu" onMouseDown={e => e.preventDefault()}>
          {more("编辑备注", () => change({ type: "rename", target: a }))}
          {more(a.pinned ? "取消置顶" : "置顶账号", () => pin(a))}
          {more("刷新额度", () => refresh(a), a.expired)}
          {more("重新授权", reauth)}
          {more("仅切换账号", () => choose(a, true), a.expired || current)}
          {more("移除账号", () => change({ type: "remove", target: a }))}
        </div>}
      </div>
    </footer>
  </article>;
}

export function AccountHub({ requireHost, onApi, onAuthenticated, onReset, onClose }: Props) {
  const [data, setData] = useState<Accounts>(empty);
  const [tab, setTab] = useState<"api" | "chat" | null>(null);
  const [modal, setModal] = useState<Modal | null>(null);
  const [search, setSearch] = useState("");
  const [page, setPage] = useState(0);
  const [busy, setBusy] = useState("");
  const [notice, setNotice] = useState("");
  const [note, setNote] = useState("");
  const login = useRef<LoginFlow | null>(null);
  const locked = useRef(false);
  const alive = useRef(false);
  const revision = useRef(0);
  const current = data.accounts.find(a => a.id === data.selected);
  const rows = visibleAccounts(data, search);
  const pages = Math.max(1, Math.ceil(rows.length / pageSize));
  const start = Math.min(page, pages - 1) * pageSize;

  async function load(initial = false) {
    const rev = ++revision.current;
    try {
      const next = await official({ action: "list" });
      if (rev !== revision.current || !alive.current) return;
      setData(next);
      if (initial) setTab(t => t ?? (next.selected ? "chat" : "api"));
    } catch (e) {
      if (alive.current && rev === revision.current) { setNotice(errorMessage(e)); setTab("chat"); }
    }
  }
  useEffect(() => {
    alive.current = true;
    void load(true);
    const focus = () => { if (!locked.current) void load(); };
    window.addEventListener("focus", focus);
    window.addEventListener("z8-accounts-changed", focus);
    return () => {
      alive.current = false;
      ++revision.current;
      window.removeEventListener("focus", focus);
      window.removeEventListener("z8-accounts-changed", focus);
      void login.current?.cancel().catch(() => {});
    };
  }, []);

  async function run(label: string, task: () => Promise<Accounts | void | null>, success = "") {
    if (locked.current) return;
    locked.current = true;
    ++revision.current;
    setBusy(label); setNotice("");
    try {
      const next = await task();
      if (next && alive.current) {
        setData(next); setModal(null); setNotice(success);
      }
    } catch (e) {
      if (alive.current) {
        setModal(null);
        await load();
        setNotice(errorMessage(e));
      }
    } finally {
      locked.current = false;
      if (alive.current) setBusy("");
    }
  }
  function close() {
    if (modal?.type === "waiting") {
      const active = login.current;
      login.current = null;
      void active?.cancel().then(() => load()).catch(e => setNotice(errorMessage(e)));
    } else if (locked.current) return;
    setModal(null);
  }
  function open(m: Modal) {
    if (m.type === "rename") setNote(m.target.note);
    setNotice(""); setModal(m);
  }
  function add(method: "local" | "browser" | "device", target?: Account) {
    setModal(null);
    void run("正在确认登录…", async () => {
      if (!(await requireHost()) || !alive.current) return;
      setPage(0); setSearch("");
      if (method === "local") return official({ action: "import" });
      const flow = new LoginFlow();
      login.current = flow;
      setModal({ type: "waiting" });
      try {
        return await flow.run(method === "device", target?.id, prompt => {
          if (alive.current && login.current === flow) setModal({ type: "waiting", prompt });
        });
      } finally {
        if (login.current === flow) login.current = null;
      }
    }, target ? "已重新授权。" : "账号已添加，当前登录方式未改变。");
  }

  const choose = (a: Account, only: boolean) => void run("正在检查应用…", async () => {
    if (!(await requireHost())) return;
    const fresh = await official({ action: "list" });
    setData(fresh);
    open({ type: "choose", target: a, only, running: fresh.running });
  });
  const refresh = (a: Account) => void run("正在刷新额度…", () => official({ action: "refresh", id: a.id }));
  const refreshAll = () => void run("正在刷新额度…", async () => {
    let failed = 0;
    for (const a of data.accounts) {
      if (!alive.current) return;
      if (a.expired) continue;
      try { setData(await official({ action: "refresh", id: a.id })); } catch { failed++; }
    }
    await load();
    setNotice(failed ? failed + " 个账号暂时无法获取额度，请检查授权或网络。" : "已完成额度刷新。");
  });

  return <div className="oa-hub">
    <div className="oa-tabs">
      <nav role="tablist" aria-label="账号类型">
        <button role="tab" aria-selected={tab === "api"} disabled={!!busy} onClick={() => setTab("api")}>Z8 账户</button>
        <button role="tab" aria-selected={tab === "chat"} disabled={!!busy} onClick={() => setTab("chat")}>ChatGPT 账号 <b>{data.accounts.length}</b></button>
      </nav>
      <button className="oa-current" disabled={!!busy} title={current?.email}
        onClick={() => { setTab(current ? "chat" : "api"); setPage(0); setSearch(""); }}>
        <i />{data.running ? "当前使用" : "已选择"} <strong>{current ? accountName(current) : "Z8 API"}</strong><ChevronRight />
      </button>
    </div>
    {(busy || notice) && <div className="oa-notice" role="status">{busy || notice}</div>}
    {tab === "api" && <div role="tabpanel"><Z8AccountPanel onLaunch={async () => {
      const ok = await onApi(); await load(); return ok;
    }} onAuthenticated={onAuthenticated} onReset={onReset} onClose={onClose} /></div>}
    {tab === "chat" && <div role="tabpanel">
      <div className="oa-toolbar">
        <label><Search /><input type="search" placeholder="搜索备注、邮箱或工作区" aria-label="搜索账号"
          value={search} onChange={e => { setSearch(e.target.value); setPage(0); }} /></label>
        <Button variant="outline" disabled={!!busy || !data.accounts.length} onClick={refreshAll}><RefreshCw />刷新额度</Button>
        <Button disabled={!!busy} onClick={() => open({ type: "add" })}><Plus />添加账号</Button>
      </div>
      <div className="oa-grid">
        {rows.slice(start, start + pageSize).map(a => <AccountCard key={a.id} a={a} current={a.id === data.selected}
          busy={!!busy} running={data.running} change={open} choose={choose} refresh={refresh}
          pin={a => void run("正在保存…", () => official({ action: "edit", id: a.id, pinned: !a.pinned }))} />)}
      </div>
      {!rows.length && <section className="oa-empty">
        <Users /><h3>{search ? "没有找到匹配的账号" : "添加你的第一个 ChatGPT 账号"}</h3>
        <p>{search ? "试试其他邮箱或备注。" : "使用官方网页授权。添加账号不会改变当前启动方式。"}</p>
        <Button disabled={!!busy} onClick={() => search ? setSearch("") : open({ type: "add" })}>
          {search ? "清空搜索" : "添加 ChatGPT 账号"}
        </Button>
      </section>}
      {pages > 1 && <div className="oa-pages">共 {rows.length} 个账号
        <Button size="icon" variant="outline" aria-label="上一页" disabled={!start} onClick={() => setPage(start / pageSize - 1)}><ChevronLeft /></Button>
        {start / pageSize + 1} / {pages}
        <Button size="icon" variant="outline" aria-label="下一页" disabled={start + pageSize >= rows.length} onClick={() => setPage(start / pageSize + 1)}><ChevronRight /></Button>
      </div>}
    </div>}
    {modal?.type === "add" && <Sheet title={modal.target ? "重新授权" : "添加 ChatGPT 账号"} close={close}>
      <p>{modal.target ? "请登录原账号及相同的工作区。将创建新的独立目录，旧目录中的会话会保留，但不会自动迁移。" : "添加账号不会切换当前身份。密码只在 OpenAI 官方网页输入。"}</p>
      <button className="oa-method" onClick={() => add("browser", modal.target)}>
        <Globe /><span>浏览器授权登录 <em>推荐</em><small>在官方网页登录，完成后自动返回</small></span><ChevronRight /></button>
      {!modal.target && <button className="oa-method" onClick={() => add("local")}>
        <Monitor /><span>导入本机账号<small>关联本机官方登录。下次启动 Z8 API 时会使用独立目录</small></span><ChevronRight /></button>}
      <button className="oa-method" onClick={() => add("device", modal.target)}>
        <Smartphone /><span>设备码登录<small>适合浏览器无法自动返回的情况</small></span><ChevronRight /></button>
      <p>新账号由官方客户端使用系统安全存储。每个账号使用独立目录，历史会话不会自动迁移。</p>
    </Sheet>}
    {modal?.type === "waiting" && <Sheet title="等待官方授权" close={close}>
      {modal.prompt?.code ? <>
        <p>请在自己的设备上打开以下官方地址，输入本次设备码。请勿把设备码发给任何人。</p>
        <p>{modal.prompt.verification}</p><output>{modal.prompt.code}</output>
      </> : <p>{modal.prompt ? "请在浏览器中完成 ChatGPT 登录。完成后，此窗口会自动关闭。" : "正在打开官方登录页面…"}</p>}
      <footer><Button variant="outline" onClick={close}>取消授权</Button></footer>
    </Sheet>}
    {modal?.type === "rename" && <Sheet title="编辑备注" close={close}>
      <form onSubmit={e => {
        e.preventDefault(); void run("正在保存…", () => official({ action: "edit", id: modal.target.id, note }));
      }}>
        <p>{modal.target.email}</p>
        <input aria-label="账号备注" maxLength={48} value={note} placeholder="如个人账号、工作账号" onChange={e => setNote(e.target.value)} />
        <footer><Button type="button" variant="outline" onClick={close}>取消</Button><Button type="submit" disabled={!!busy}>保存</Button></footer>
      </form>
    </Sheet>}
    {modal?.type === "remove" && <Sheet title="移除账号" close={close}>
      <p>{modal.target.email} · {modal.target.workspace || modal.target.plan}</p>
      <p>{modal.target.id === data.selected ? "请先切换到其他账号或 Z8 API，再移除当前账号。"
        : modal.target.local ? "只解除本机关联，保留原来的登录与会话。" : "将退出这个独立目录中的官方登录并移除账号卡片。已保存的本地会话将保留。"}</p>
      <footer><Button variant="outline" onClick={close}>取消</Button>
        <Button disabled={!!busy || modal.target.id === data.selected} onClick={() => void run("正在移除…",
          () => official({ action: "remove", id: modal.target.id }), "已移除账号。")}>确认移除</Button></footer>
    </Sheet>}
    {modal?.type === "choose" && <Sheet title={modal.only ? "仅切换账号" : modal.running ? "切换并重启 Codex" : "启动 Codex"} close={close}>
      <p>当前使用 {current?.email || "Z8 API"}</p>
      <strong>{modal.target.email} · {modal.target.workspace || modal.target.plan}</strong>
      <p>编程将使用该 ChatGPT 账号的可用额度。原有 API 配置保留。官方模式直接启动桌面版，暂不加载 Z8 增强。</p>
      {modal.running && <p className="oa-danger">会关闭正在运行的 Codex 并中断任务。请先保存工作。</p>}
      {modal.only && <p>只更新下次启动所用的账号，本次不启动。</p>}
      <footer><Button variant="outline" disabled={!!busy} onClick={close}>取消</Button>
        <Button disabled={!!busy} onClick={() => void run("正在验证账号…", async () => {
          const next = await official({ action: "choose", id: modal.target.id, only: modal.only, confirmed: modal.running });
          setSearch(""); setPage(0); return next;
        }, modal.only ? "已切换账号。" : "已启动官方桌面应用。")}>
          {busy || (modal.only ? "确认切换" : modal.running ? "确认重启" : "确认启动")}
        </Button></footer>
    </Sheet>}
  </div>;
}
