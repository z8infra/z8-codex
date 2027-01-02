//! A private, short-lived stdio connection to the signed desktop's app-server.
//! No server output, callback URL or account tokens go into diagnostics.
use super::*;
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout},
    time::{Duration, Instant, timeout},
};

pub(super) struct Server {
    _child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    seq: u64,
    completion: Option<Value>,
}
impl Server {
    pub(super) async fn start(home: &Path, local: bool) -> Result<Self> {
        let host = runtime::host()?;
        let mut command = runtime::command(&host.cli, home);
        command.arg("app-server");
        if !local {
            command.args(["-c", "cli_auth_credentials_store=\"keyring\""]);
        }
        let mut child = tokio::process::Command::from(command)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("无法启动官方登录服务。")?;
        let mut s = Self {
            stdin: child.stdin.take().context(NETWORK)?,
            lines: BufReader::new(child.stdout.take().context(NETWORK)?).lines(),
            seq: 0,
            completion: None,
            _child: child,
        };
        let hello = s
            .request(
                "initialize",
                json!({
                    "clientInfo": {"name":"z8_accounts", "version":env!("CARGO_PKG_VERSION")},
                    "capabilities": {}
                }),
            )
            .await?;
        if let Some(actual) = hello["codexHome"].as_str() {
            ensure!(
                Path::new(actual).canonicalize().ok() == Some(home.canonicalize().context(BROKEN)?),
                "官方登录服务未使用指定的账号目录。"
            );
        }
        s.send(json!({"method":"initialized"})).await?;
        Ok(s)
    }
    async fn send(&mut self, v: Value) -> Result<()> {
        let mut buf = serde_json::to_vec(&v)?;
        buf.push(b'\n');
        self.stdin.write_all(&buf).await.context(NETWORK)?;
        self.stdin.flush().await.context(NETWORK)
    }
    async fn next(&mut self) -> Result<Value> {
        let line = self
            .lines
            .next_line()
            .await
            .context(NETWORK)?
            .context(NETWORK)?;
        let msg: Value = serde_json::from_str(&line).map_err(|_| anyhow::anyhow!(NETWORK))?;
        if msg["method"] == "account/login/completed" {
            self.completion = Some(msg["params"].clone());
        }
        Ok(msg)
    }
    pub(super) async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        let id = self.seq;
        timeout(Duration::from_secs(18), async {
            self.send(json!({"id":id,"method":method,"params":params}))
                .await?;
            loop {
                let msg = self.next().await?;
                if msg["id"].as_u64() != Some(id) || msg.get("method").is_some() {
                    continue;
                }
                if let Some(err) = msg.get("error") {
                    let reason = err["message"]
                        .as_str()
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    if ["unauthorized", "401", "token expired", "not logged in"]
                        .iter()
                        .any(|v| reason.contains(v))
                    {
                        anyhow::bail!(EXPIRED)
                    }
                    if reason.contains("keyring") || reason.contains("keychain") {
                        anyhow::bail!("无法访问系统安全存储，请解锁后重试。")
                    }
                    if err["code"] == -32601 {
                        anyhow::bail!("当前桌面应用不支持该操作，请更新官方桌面应用。")
                    }
                    anyhow::bail!(NETWORK)
                }
                return msg.get("result").cloned().context(NETWORK);
            }
        })
        .await
        .context("官方服务响应超时，请重试。")?
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    pub ticket: String,
    pub url: String,
    pub code: Option<String>,
}
fn parse_prompt(data: &Value, device: bool) -> Result<Prompt> {
    let (kind, field) = if device {
        ("chatgptDeviceCode", "verificationUrl")
    } else {
        ("chatgpt", "authUrl")
    };
    ensure!(data["type"] == kind, NETWORK);
    let url = data[field].as_str().context(NETWORK)?;
    let parsed = reqwest::Url::parse(url).map_err(|_| anyhow::anyhow!(NETWORK))?;
    ensure!(
        parsed.scheme() == "https"
            && parsed.port().is_none()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && matches!(
                parsed.host_str(),
                Some("auth.openai.com" | "chatgpt.com" | "auth0.openai.com" | "auth.chatgpt.com")
            ),
        "授权地址未通过官方域名检查。"
    );
    let code = if device {
        Some(
            text(&data["userCode"])
                .filter(|v| {
                    v.len() <= 32 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                })
                .context(NETWORK)?,
        )
    } else {
        None
    };
    Ok(Prompt {
        ticket: uuid(),
        url: url.to_owned(),
        code,
    })
}

pub struct Login {
    server: Server,
    id: String,
    ticket: String,
    home: String,
    target: Option<Account>,
    expires: Instant,
}
impl Login {
    pub async fn wait_expiry() {
        tokio::time::sleep(Duration::from_secs(602)).await;
    }

    pub async fn begin(device: bool, replace: Option<&str>) -> Result<(Self, Prompt)> {
        let target = replace.map(|id| list()?.get(id).cloned()).transpose()?;
        if let Some(a) = &target {
            ensure!(
                selected()?.as_deref() != Some(&a.id) || !desktop_running(),
                "请先退出使用该账号的 Codex 后再重新授权。"
            );
        }
        let home = uuid();
        let path = root().join(&home);
        private_dir(&root())?;
        private_dir(&path)?;
        atomic_private_write(
            &path.join("config.toml"),
            b"cli_auth_credentials_store = \"keyring\"\n",
        )
        .context(BROKEN)?;
        validate_home(&path, false)?;
        let mut server = Server::start(&path, false).await?;
        let kind = if device {
            "chatgptDeviceCode"
        } else {
            "chatgpt"
        };
        let reply = server
            .request("account/login/start", json!({"type":kind}))
            .await?;
        let prompt = parse_prompt(&reply, device)?;
        let id = text(&reply["loginId"]).context(NETWORK)?;
        Ok((
            Self {
                server,
                id,
                ticket: prompt.ticket.clone(),
                home,
                target,
                expires: Instant::now() + Duration::from_secs(600),
            },
            prompt,
        ))
    }
    pub fn ticket(&self) -> &str {
        &self.ticket
    }
    pub fn expired(&self) -> bool {
        Instant::now() >= self.expires
    }
    pub async fn cancel(mut self) {
        let _ = timeout(
            Duration::from_secs(2),
            self.server
                .request("account/login/cancel", json!({"loginId":self.id})),
        )
        .await;
        // This session is a new, uncommitted home, never the user's existing login.
        let _ = timeout(
            Duration::from_secs(3),
            self.server.request("account/logout", json!({})),
        )
        .await;
    }
    pub async fn poll(&mut self) -> Result<bool> {
        ensure!(!self.expired(), "本次授权已超时，请重新添加。");
        let ready = timeout(Duration::from_millis(420), async {
            loop {
                if let Some(event) = self.server.completion.take() {
                    if event["loginId"] == self.id {
                        ensure!(
                            event["success"] == true,
                            "官方授权未完成，请重新登录或使用设备码。"
                        );
                        return Ok::<(), anyhow::Error>(());
                    }
                }
                self.server.next().await?;
            }
        })
        .await;
        match ready {
            Err(_) => return Ok(false),
            Ok(r) => r?,
        }
        validate_home(&root().join(&self.home), false)?;
        let mut a = identity(&mut self.server, &self.home, false).await?;
        quota(&mut self.server, &mut a).await;
        ensure!(!a.expired, EXPIRED);
        // Confirm the OS store is readable by another process before replacing
        // any previous entry. A successful browser callback alone isn't enough.
        let mut reader = Server::start(&a.path()?, false).await?;
        let persisted = identity(&mut reader, &a.home, false).await?;
        ensure!(a.matches(&persisted), CHANGED);
        drop(reader);
        let old = self.target.as_ref();
        update(|s| {
            if let Some(prev) = old {
                ensure!(s.get(&prev.id)?.home == prev.home, CHANGED)
            }
            s.insert(a, old.map(|v| v.id.as_str()))
        })?;
        // Only revoke a previous managed login after the new one has been saved.
        if let Some(prev) = old.filter(|a| !a.local) {
            if let Ok(path) = prev.path() {
                if let Ok(mut server) = Server::start(&path, false).await {
                    let _ = server.request("account/logout", json!({})).await;
                }
            }
        }
        Ok(true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_official_login_origins_and_matching_flows() {
        let mut d = json!({"type":"chatgptDeviceCode","userCode":"TEST-123","verificationUrl":"https://auth.openai.com/codex/device"});
        assert!(parse_prompt(&d, true).is_ok());
        assert!(parse_prompt(&d, false).is_err());
        for bad in [
            "http://auth.openai.com",
            "https://chatgpt.com.example.org",
            "https://evil@auth.openai.com",
            "file:///tmp/login",
            "https://auth.openai.com:1234",
        ] {
            d["verificationUrl"] = json!(bad);
            assert!(parse_prompt(&d, true).is_err());
        }
    }
}
