use super::*;
use crate::{app_paths, settings::SettingsStore, watcher};
use std::process::{Command, Stdio};

pub(super) struct Host {
    pub cli: PathBuf,
    exe: PathBuf,
}
const UNTRUSTED: &str = "请先安装并选择可验证的官方 ChatGPT 或 Codex 桌面应用。";

pub(super) fn host() -> Result<Host> {
    let saved = SettingsStore::default()
        .load()
        .context(BROKEN)?
        .codex_app_path;
    let dir = app_paths::resolve_codex_app_dir_with_saved(None, Some(&saved)).context(UNTRUSTED)?;
    ensure!(
        !app_paths::saved_host_changed(Some(&saved), Some(&dir)),
        "请先在安装维护中确认更新后的桌面应用路径。"
    );
    verified_host(&dir)
}

fn verified_host(dir: &Path) -> Result<Host> {
    let root = dir.canonicalize().context(UNTRUSTED)?;
    let cli = app_paths::find_bundled_codex_cli(dir).context(UNTRUSTED)?;
    let exe = app_paths::build_codex_executable(dir);
    ensure!(
        cli.canonicalize().context(UNTRUSTED)?.starts_with(&root)
            && exe.canonicalize().context(UNTRUSTED)?.starts_with(&root),
        UNTRUSTED
    );
    #[cfg(windows)]
    {
        let allowed = app_paths::registered_windows_packages()
            .context(UNTRUSTED)?
            .iter()
            .any(|p| {
                app_paths::normalize_codex_app_path(&p.install_location)
                    .and_then(|path| path.canonicalize().ok())
                    .as_ref()
                    == Some(&root)
            });
        ensure!(
            allowed,
            "为保护官方账号，请使用 Microsoft Store 或官方 MSIX 安装的桌面版。"
        );
    }
    #[cfg(target_os = "macos")]
    {
        let requirement = r#"anchor apple generic and certificate leaf[subject.OU] = "2DC432GLL2" and (identifier "com.openai.codex" or identifier "com.openai.codex.beta" or identifier "com.openai.codex.dev")"#;
        let status = Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict", &format!("-R={requirement}")])
            .arg(dir)
            .stderr(Stdio::null())
            .status()
            .context(UNTRUSTED)?;
        ensure!(status.success(), UNTRUSTED);
        let cli_status = Command::new("/usr/bin/codesign")
            .args([
                "--verify",
                "--strict",
                r#"-R=anchor apple generic and certificate leaf[subject.OU] = "2DC432GLL2""#,
            ])
            .arg(&cli)
            .stderr(Stdio::null())
            .status()
            .context(UNTRUSTED)?;
        ensure!(cli_status.success(), UNTRUSTED);
    }
    ensure!(cfg!(any(windows, target_os = "macos")), UNTRUSTED);
    Ok(Host { cli, exe })
}

pub(super) fn command(exe: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.current_dir(home)
        .env("CODEX_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for name in [
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "OPENAI_API_BASE",
        "CODEX_API_KEY",
        "CODEX_ACCESS_TOKEN",
        "CODEX_APP_SERVER_URL",
        "CODEX_APP_SERVER_TOKEN",
        "CODEX_INTERNAL_ORIGINATOR_OVERRIDE",
        "CHATGPT_BASE_URL",
        "NODE_OPTIONS",
        "ELECTRON_RUN_AS_NODE",
        "CODEX_CONFIG",
        "CODEX_CONFIG_OVERRIDES",
    ] {
        cmd.env_remove(name);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::windows_create_no_window());
    }
    cmd
}

pub fn desktop_running() -> bool {
    !watcher::find_codex_processes().is_empty()
}

fn select(a: &Account) -> Result<()> {
    update(|s| {
        ensure!(s.get(&a.id)?.home == a.home, CHANGED);
        s.selected = Some(a.id.clone());
        Ok(())
    })
}

/// Revalidate identity before any user-confirmed stop. Never copy credentials.
pub async fn launch_official(id: &str, only: bool, confirmed: bool) -> Result<()> {
    private_dir(&root())?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root().join("launch.lock"))
        .context(BROKEN)?;
    fs2::FileExt::try_lock_exclusive(&lock).context("正在切换账号，请等待完成。")?;
    let saved = list()?.get(id)?.clone();
    ensure!(!saved.expired, EXPIRED);
    let path = saved.path()?;
    let mut running = watcher::find_codex_processes();
    running.sort_unstable();
    ensure!(
        running.is_empty() || confirmed,
        "Codex 正在运行。请先保存工作，退出后切换，或确认重启。"
    );
    let host = host()?;
    {
        let mut server = Server::start(&path, saved.local).await?;
        let fresh = identity(&mut server, &saved.home, saved.local).await?;
        ensure!(saved.matches(&fresh), CHANGED);
    }
    let dir = root().join("desktop").join(&saved.id);
    private_dir(&dir)?;
    ensure!(list()?.get(id)?.home == saved.home, CHANGED);
    if !running.is_empty() {
        let now = watcher::find_codex_processes();
        ensure!(
            now.iter().all(|pid| running.contains(pid)),
            "运行中的应用已变化，请重新确认。"
        );
        watcher::stop_codex_processes_and_wait();
    }
    ensure!(!desktop_running(), "Codex 尚未退出，请稍后重试。");
    ensure!(list()?.get(id)?.home == saved.home, CHANGED);
    if only {
        return select(&saved);
    }
    // Direct spawn is intentional. Store activation and LaunchServices may drop
    // per-process environment variables. Do not share a browser profile either.
    let mut cmd = command(&host.exe, &path);
    cmd.arg(format!("--user-data-dir={}", dir.to_string_lossy()));
    let mut child = cmd
        .spawn()
        .context("无法启动官方桌面应用，已保留原选择。")?;
    tokio::time::sleep(std::time::Duration::from_millis(1400)).await;
    ensure!(
        child.try_wait().context(NETWORK)?.is_none(),
        "桌面应用已退出，未切换账号，请检查安装。"
    );
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    select(&saved)
}
