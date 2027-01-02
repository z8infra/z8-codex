//! The WebView receives account metadata and, only during device flow, a
//! short-lived user code. The OAuth callback and URL stay in native code.
use codex_plus_core::official_accounts as accounts;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::OnceLock;
use tauri::async_runtime::Mutex;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    List,
    Import,
    Begin {
        device: bool,
        replace: Option<String>,
    },
    Poll {
        ticket: String,
    },
    Cancel {
        ticket: String,
    },
    Refresh {
        id: String,
    },
    Edit {
        id: String,
        note: Option<String>,
        pinned: Option<bool>,
    },
    Remove {
        id: String,
    },
    Choose {
        id: String,
        only: bool,
        confirmed: bool,
    },
}
fn pending() -> &'static Mutex<Option<accounts::Login>> {
    static LOGIN: OnceLock<Mutex<Option<accounts::Login>>> = OnceLock::new();
    LOGIN.get_or_init(|| Mutex::new(None))
}

fn snapshot() -> anyhow::Result<Value> {
    let state = accounts::list()?;
    let mut public = serde_json::to_value(state)?;
    if let Some(items) = public["accounts"].as_array_mut() {
        for item in items {
            if let Some(obj) = item.as_object_mut() {
                obj.remove("home");
                obj.remove("userId");
            }
        }
    }
    public["running"] = json!(accounts::desktop_running());
    Ok(public)
}
async fn execute(request: Action) -> anyhow::Result<Value> {
    if matches!(request, Action::List) {
        return snapshot();
    }
    let mut login = pending().lock().await;
    if login.as_ref().is_some_and(accounts::Login::expired) {
        if let Some(old) = login.take() {
            old.cancel().await;
        }
    }
    match request {
        Action::List => unreachable!(),
        Action::Begin { device, replace } => {
            anyhow::ensure!(login.is_none(), "已有授权正在进行，请先取消或等待完成。");
            let (attempt, prompt) = accounts::Login::begin(device, replace.as_deref()).await?;
            let opened = crate::commands::open_url(&prompt.url).is_ok();
            if !opened && !device {
                attempt.cancel().await;
                anyhow::bail!("无法打开系统浏览器，请改用设备码登录。")
            }
            let ticket = prompt.ticket.clone();
            *login = Some(attempt);
            tauri::async_runtime::spawn(async move {
                accounts::Login::wait_expiry().await;
                let mut guard = pending().lock().await;
                if guard
                    .as_ref()
                    .is_some_and(|v| v.ticket() == ticket && v.expired())
                {
                    if let Some(old) = guard.take() {
                        old.cancel().await;
                    }
                }
            });
            return Ok(
                json!({"ticket":prompt.ticket,"code":prompt.code,"verification":device.then_some(prompt.url)}),
            );
        }
        Action::Cancel { ticket } => {
            if login.as_ref().is_some_and(|v| v.ticket() == ticket) {
                if let Some(prev) = login.take() {
                    prev.cancel().await;
                }
            }
            return Ok(Value::Null);
        }
        Action::Poll { ticket } => {
            anyhow::ensure!(
                login.as_ref().is_some_and(|v| v.ticket() == ticket),
                "授权已结束，请重新添加。"
            );
            let Some(mut attempt) = login.take() else {
                anyhow::bail!("本次授权已结束。")
            };
            match attempt.poll().await {
                Ok(false) => {
                    *login = Some(attempt);
                    return Ok(Value::Null);
                }
                Ok(true) => {}
                Err(error) => {
                    attempt.cancel().await;
                    return Err(error);
                }
            }
        }
        _ if login.is_some() => anyhow::bail!("请先完成或取消当前授权。"),
        Action::Import => accounts::import_local().await?,
        Action::Refresh { id } => accounts::refresh(&id).await?,
        Action::Edit { id, note, pinned } => accounts::metadata(&id, note.as_deref(), pinned)?,
        Action::Remove { id } => accounts::remove(&id).await?,
        Action::Choose {
            id,
            only,
            confirmed,
        } => accounts::launch_official(&id, only, confirmed).await?,
    }
    snapshot()
}

#[tauri::command]
pub async fn official_accounts(request: Action) -> Result<Value, String> {
    execute(request).await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ipc_accepts_profile_ids_but_never_auth_files_or_tokens() {
        for req in [
            json!({"action":"begin","device":true}),
            json!({"action":"choose","id":"test","only":true,"confirmed":false}),
            json!({"action":"edit","id":"test","note":"work"}),
            json!({"action":"import"}),
        ] {
            assert!(serde_json::from_value::<Action>(req).is_ok());
        }
        for req in [
            json!({"action":"begin","device":true,"password":"invalid"}),
            json!({"action":"choose","id":"test","only":true}),
            json!({"action":"choose","id":"test","only":true,"confirmed":true,"home":"tmp"}),
            json!({"action":"edit","id":"test","token":"invalid"}),
        ] {
            assert!(serde_json::from_value::<Action>(req).is_err());
        }
    }
}
