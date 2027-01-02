//! A local index only. Codex owns authentication and credential refresh.
mod rpc;
mod runtime;
use crate::{paths::default_app_state_dir, settings::atomic_private_write};
use anyhow::{Context, Result, ensure};
use rpc::Server;
pub use rpc::{Login, Prompt};
pub use runtime::{desktop_running, launch_official};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
const EXPIRED: &str = "此账号需要重新授权。";
const MISSING: &str = "账号列表已变化，请刷新。";
const CHANGED: &str = "登录的账号或工作区不一致，未替换原记录。";
const BROKEN: &str = "无法读取本机账号列表，原数据已保留。";
const LINKED: &str = "当前没有可关联的本机官方登录。请使用浏览器授权。";
const NETWORK: &str = "官方服务暂时不可用，请检查网络或更新桌面应用。";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Index {
    pub selected: Option<String>,
    pub accounts: Vec<Account>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Account {
    pub id: String,
    home: String,
    user_id: Option<String>,
    workspace_id: Option<String>,
    email: String,
    workspace: Option<String>,
    plan: String,
    note: String,
    pinned: bool,
    local: bool,
    expired: bool,
    limits: Vec<Limit>,
    updated: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Limit {
    minutes: Option<u64>,
    remaining: f64,
    reset: Option<u64>,
}
fn limits(data: &Value) -> Vec<Limit> {
    let bucket = data
        .pointer("/rateLimitsByLimitId/codex")
        .filter(|v| v.is_object())
        .unwrap_or(&data["rateLimits"]);
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|key| {
            let w = &bucket[key];
            Some(Limit {
                minutes: w["windowDurationMins"].as_u64().filter(|v| *v > 0),
                remaining: (100.0 - w["usedPercent"].as_f64()?).clamp(0., 100.),
                reset: w["resetsAt"].as_u64().filter(|v| *v > 0),
            })
        })
        .collect()
}
fn text(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.len() <= 320 && !v.chars().any(char::is_control))
        .map(str::to_owned)
}
fn uuid() -> String {
    Uuid::new_v4().to_string()
}
fn valid(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|v| v.to_string() == id)
}
impl Account {
    fn from_read(data: &Value, home: &str, local: bool) -> Result<Self> {
        let a = &data["account"];
        ensure!(a["type"] == "chatgpt", EXPIRED);
        Ok(Self {
            id: uuid(),
            home: home.into(),
            user_id: text(&data["userId"]),
            workspace_id: text(&a["workspaceId"]).or_else(|| text(&a["accountId"])),
            email: text(&a["email"]).context(EXPIRED)?,
            workspace: text(&a["workspaceName"]),
            plan: text(&a["planType"]).unwrap_or_else(|| "unknown".into()),
            note: String::new(),
            pinned: false,
            local,
            expired: false,
            limits: vec![],
            updated: None,
        })
    }
    fn matches(&self, a: &Self) -> bool {
        self.email.eq_ignore_ascii_case(&a.email)
            && match &self.workspace_id {
                Some(id) => a.workspace_id.as_ref() == Some(id),
                None => self.workspace == a.workspace,
            }
            && self
                .user_id
                .as_ref()
                .is_none_or(|v| Some(v) == a.user_id.as_ref())
    }
    fn path(&self) -> Result<PathBuf> {
        ensure!(valid(&self.home), BROKEN);
        let path = if self.local {
            crate::codex_home::original_codex_home_dir()
        } else {
            root().join(&self.home)
        };
        validate_home(&path, self.local)?;
        Ok(path)
    }
}
impl Index {
    fn get(&self, id: &str) -> Result<&Account> {
        self.accounts.iter().find(|a| a.id == id).context(MISSING)
    }
    fn validate(&self) -> Result<()> {
        let mut names = std::collections::HashSet::new();
        let mut homes = std::collections::HashSet::new();
        for a in &self.accounts {
            ensure!(
                valid(&a.id) && valid(&a.home) && names.insert(&a.id) && homes.insert(&a.home),
                BROKEN
            )
        }
        ensure!(
            self.accounts.iter().filter(|a| a.local).count() <= 1,
            BROKEN
        );
        ensure!(
            self.selected.as_ref().is_none_or(|v| self.get(v).is_ok()),
            BROKEN
        );
        Ok(())
    }
    fn insert(&mut self, mut a: Account, replace: Option<&str>) -> Result<()> {
        let local = self.accounts.iter().find(|v| v.local && a.local);
        if let Some(id) = replace.or_else(|| local.map(|v| v.id.as_str())) {
            let old = self.get(id)?;
            ensure!(old.matches(&a), CHANGED);
            a.id = old.id.clone();
            a.note = old.note.clone();
            a.pinned = old.pinned;
            self.accounts.retain(|v| v.id != a.id);
        } else {
            ensure!(
                !self
                    .accounts
                    .iter()
                    .any(|old| old.matches(&a)
                        && (a.workspace.is_some() || a.workspace_id.is_some())),
                "该账号已在列表中，请使用重新授权。"
            );
        }
        self.accounts.push(a);
        Ok(())
    }
}
fn root() -> PathBuf {
    default_app_state_dir().join("chatgpt-accounts")
}
fn private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).context("无法创建本机账号目录。")?;
    ensure!(dir.is_dir() && !dir.is_symlink(), BROKEN);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).context(BROKEN)?;
    }
    Ok(())
}
fn validate_home(home: &Path, local: bool) -> Result<()> {
    ensure!(
        home.is_absolute() && home.is_dir() && !home.is_symlink(),
        LINKED
    );
    let file = home.join("config.toml");
    ensure!(!file.is_symlink(), BROKEN);
    let cfg: toml::Value = if local && !file.exists() {
        toml::Value::Table(Default::default())
    } else {
        fs::read_to_string(file)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .context("本机配置不可用，请检查 Codex 配置。")?
    };
    ensure!(
        cfg.get("model_provider")
            .is_none_or(|v| v.as_str() == Some("openai"))
            && ["chatgpt_base_url", "openai_base_url", "profile"]
                .iter()
                .all(|k| cfg.get(k).is_none())
            && cfg
                .get("model_providers")
                .and_then(|v| v.get("openai"))
                .is_none(),
        LINKED
    );
    if !local {
        ensure!(
            cfg.get("cli_auth_credentials_store")
                .and_then(|v| v.as_str())
                == Some("keyring")
                && !home.join("auth.json").exists(),
            "未使用系统安全存储，已停止操作。"
        )
    }
    Ok(())
}
fn read_index(path: &Path) -> Result<Index> {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Index::default()),
        _ => anyhow::bail!(BROKEN),
    };
    let state: Index = serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!(BROKEN))?;
    state.validate()?;
    Ok(state)
}
pub fn list() -> Result<Index> {
    read_index(&root().join("accounts.json"))
}
fn update_in(dir: &Path, edit: impl FnOnce(&mut Index) -> Result<()>) -> Result<()> {
    private_dir(dir)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("accounts.lock"))
        .context(BROKEN)?;
    fs2::FileExt::try_lock_exclusive(&lock).context("账号正在更新，请稍后重试。")?;
    let path = dir.join("accounts.json");
    let mut state = read_index(&path)?;
    edit(&mut state)?;
    state.validate()?;
    atomic_private_write(&path, &serde_json::to_vec_pretty(&state)?)
        .context("无法保存本机账号列表。")
}
fn update(edit: impl FnOnce(&mut Index) -> Result<()>) -> Result<()> {
    update_in(&root(), edit)
}
pub fn metadata(id: &str, note: Option<&str>, pin: Option<bool>) -> Result<()> {
    update(|s| {
        let a = s
            .accounts
            .iter_mut()
            .find(|v| v.id == id)
            .context(MISSING)?;
        if let Some(note) = note {
            ensure!(
                note.chars().count() <= 48 && !note.chars().any(char::is_control),
                "备注最多 48 个字符。"
            );
            a.note = note.trim().into();
        }
        if let Some(v) = pin {
            a.pinned = v
        }
        Ok(())
    })
}

pub fn selected() -> Result<Option<String>> {
    Ok(list()?.selected)
}
pub fn api_selected() -> Result<()> {
    if selected()?.is_some() {
        update(|s| {
            s.selected = None;
            Ok(())
        })?;
    }
    Ok(())
}
// A linked home is never copied into an API profile. Only explicit API launch
// creates this workspace, preserving the original login and its local history.
pub fn prepare_api_home() -> Result<()> {
    if list()?.accounts.iter().any(|a| a.local) {
        private_dir(&root().join("z8-api"))?;
    }
    Ok(())
}
pub fn separate_api_home() -> Option<PathBuf> {
    let path = root().join("z8-api");
    path.is_dir().then_some(path)
}
pub fn defer_api_changes() -> Result<bool> {
    let s = list()?;
    Ok(s.selected.is_some() || s.accounts.iter().any(|a| a.local) && separate_api_home().is_none())
}

async fn identity(server: &mut Server, slot: &str, local: bool) -> Result<Account> {
    let data = server
        .request("account/read", json!({"refreshToken":false}))
        .await?;
    Account::from_read(&data, slot, local)
}
async fn quota(server: &mut Server, a: &mut Account) {
    let response = server.request("account/rateLimits/read", json!({})).await;
    if response
        .as_ref()
        .is_err_and(|err| err.to_string() == EXPIRED)
    {
        a.expired = true;
    }
    if let Ok(data) = response {
        a.limits = limits(&data);
        if !a.limits.is_empty() {
            a.updated = Some(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            );
        }
    }
}
pub async fn import_local() -> Result<()> {
    let path = crate::codex_home::original_codex_home_dir();
    validate_home(&path, true)?;
    let mut server = Server::start(&path, true).await?;
    let mut a = identity(&mut server, &uuid(), true)
        .await
        .map_err(|_| anyhow::anyhow!(LINKED))?;
    quota(&mut server, &mut a).await;
    update(|s| s.insert(a, None))
}
pub async fn refresh(id: &str) -> Result<()> {
    let old = list()?.get(id)?.clone();
    let mut server = Server::start(&old.path()?, old.local).await?;
    let mut a = match identity(&mut server, &old.home, old.local).await {
        Ok(a) if old.matches(&a) => a,
        Err(e) if e.to_string() != EXPIRED => return Err(e),
        _ => {
            update(|s| {
                let a = s
                    .accounts
                    .iter_mut()
                    .find(|v| v.id == id && v.home == old.home)
                    .context(MISSING)?;
                a.expired = true;
                a.limits.clear();
                a.updated = None;
                Ok(())
            })?;
            anyhow::bail!(EXPIRED)
        }
    };
    quota(&mut server, &mut a).await;
    let fetched = a.updated.is_some();
    let expired = a.expired;
    update(|s| {
        ensure!(s.get(id)?.home == old.home, CHANGED);
        s.insert(a, Some(id))
    })?;
    ensure!(!expired, EXPIRED);
    ensure!(fetched, "官方未返回额度，请稍后重新刷新。");
    Ok(())
}
pub async fn remove(id: &str) -> Result<()> {
    let index = list()?;
    ensure!(
        index.selected.as_deref() != Some(id),
        "请先切换到其他账号或 Z8 API，再移除当前账号。"
    );
    let old = index.get(id)?;
    if !old.local {
        let mut server = Server::start(&old.path()?, false).await?;
        server.request("account/logout", json!({})).await?;
    }
    update(|s| {
        ensure!(
            s.get(id)?.home == old.home && s.selected.as_deref() != Some(id),
            CHANGED
        );
        s.accounts.retain(|a| a.id != id);
        Ok(())
    })
}
#[cfg(test)]
mod tests;
