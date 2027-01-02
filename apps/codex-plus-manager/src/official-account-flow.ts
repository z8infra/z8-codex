import { invoke } from "@tauri-apps/api/core";

export type Quota = { minutes: number | null; remaining: number; reset: number | null };
export type OfficialAccount = {
  id: string;
  email: string;
  workspace: string | null;
  plan: string;
  note: string;
  local: boolean;
  pinned: boolean;
  expired: boolean;
  limits: Quota[];
  updated: number | null;
};
export type Accounts = { selected: string | null; running: boolean; accounts: OfficialAccount[] };
export type Prompt = { ticket: string; code: string | null; verification: string | null };
type Change =
  | { action: "list" | "import" }
  | { action: "edit"; id: string; note?: string; pinned?: boolean }
  | { action: "remove" | "refresh"; id: string }
  | { action: "choose"; id: string; only: boolean; confirmed: boolean };
type Request = Change | { action: "begin"; device: boolean; replace?: string }
  | { action: "poll" | "cancel"; ticket: string };

export function official<T = Accounts>(request: Request): Promise<T> {
  return invoke<T>("official_accounts", { request });
}

export function visibleAccounts(state: Accounts, search: string) {
  const term = search.trim().toLowerCase();
  return state.accounts.filter(a =>
    [a.email, a.note, a.workspace, a.plan].some(value => value?.toLowerCase().includes(term)),
  ).sort((a, b) => Number(b.id === state.selected) - Number(a.id === state.selected)
    || Number(b.pinned) - Number(a.pinned) || (a.note || a.email).localeCompare(b.note || b.email));
}

export const accountName = (a: OfficialAccount) => a.note || a.email.split("@")[0] || a.email;
export function period(minutes: number | null) {
  if (minutes === 10080) return "每周剩余";
  if (!minutes) return "剩余额度";
  if (minutes % 1440 === 0) return (minutes / 1440) + " 天剩余";
  if (minutes % 60 === 0) return (minutes / 60) + " 小时剩余";
  return minutes + " 分钟剩余";
}
export function errorMessage(e: unknown) {
  return typeof e === "string" ? e : "账号操作未完成，请稍后重试。";
}

// Keep authorization scoped to this view. A late response cannot activate
// a profile, reopen a dismissed dialog, or cancel somebody else's ticket.
export class LoginFlow {
  private ticket?: string;
  private stopped = false;
  constructor(private readonly request = official, private readonly pause = () =>
    new Promise<void>(resolve => setTimeout(resolve, 550))) {}

  async run(device: boolean, replace: string | undefined, show: (p: Prompt) => void) {
    const prompt = await this.request<Prompt>({ action: "begin", device, replace });
    this.ticket = prompt.ticket;
    if (this.stopped) {
      await this.cancel();
      return null;
    }
    show(prompt);
    while (!this.stopped) {
      await this.pause();
      if (this.stopped) return null;
      const result = await this.request<Accounts | null>({ action: "poll", ticket: prompt.ticket }).catch(async error => {
        if (this.stopped) return null;
        await this.cancel().catch(() => {});
        throw error;
      });
      if (result) {
        this.ticket = undefined;
        return this.stopped ? null : result;
      }
    }
    return null;
  }

  async cancel() {
    this.stopped = true;
    const ticket = this.ticket;
    this.ticket = undefined;
    if (ticket) await this.request<null>({ action: "cancel", ticket });
  }
}
