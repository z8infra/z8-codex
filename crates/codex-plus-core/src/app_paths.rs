use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[cfg(windows)]
use anyhow::{Context, bail};

#[derive(Debug, Clone, Copy)]
struct AppPackageSpec {
    identity: &'static str,
    app_id: &'static str,
    executable_names: &'static [&'static str],
    priority: u8,
}

const CODEX_PACKAGE_EXECUTABLES: &[&str] = &["ChatGPT.exe", "Codex.exe", "codex.exe"];
#[cfg(not(target_os = "linux"))]
const STANDALONE_CODEX_EXECUTABLES: &[&str] = &["ChatGPT.exe", "Codex.exe", "codex.exe"];

/// Linux 可执行文件名（原生优先，兼容便携包）
#[cfg(target_os = "linux")]
const LINUX_CODEX_EXECUTABLES: &[&str] = &[
    "ChatGPT",
    "chatgpt",
    "Codex",
    "codex",
    "ChatGPT.exe",
    "Codex.exe",
    "codex.exe",
];


#[cfg(windows)]
const OPENAI_PACKAGE_FAMILY_NAMES: &[&str] = &[
    "OpenAI.Codex_2p2nqsd0c76g0",
    "OpenAI.CodexBeta_2p2nqsd0c76g0",
    "OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0",
];

#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegisteredWindowsPackage {
    pub full_name: String,
    pub install_location: PathBuf,
}

const APP_PACKAGE_SPECS: &[AppPackageSpec] = &[
    AppPackageSpec {
        identity: "OpenAI.Codex",
        app_id: "App",
        executable_names: CODEX_PACKAGE_EXECUTABLES,
        priority: 1,
    },
    AppPackageSpec {
        identity: "OpenAI.CodexBeta",
        app_id: "App",
        executable_names: CODEX_PACKAGE_EXECUTABLES,
        priority: 1,
    },
    AppPackageSpec {
        identity: "OpenAI.ChatGPT-Desktop",
        app_id: "App",
        executable_names: CODEX_PACKAGE_EXECUTABLES,
        // Codex 已迁移为新的 ChatGPT Desktop；同机并存时优先新宿主。
        priority: 2,
    },
];

pub fn find_latest_codex_app_dir(root: &Path) -> Option<PathBuf> {
    let mut matches = std::fs::read_dir(root)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let spec = package_spec_from_path(&path)?;
            let version = version_tuple(&path)?;
            let app_dir = package_entry_dir(&path, spec)?;
            Some((spec.priority, version, app_dir))
        })
        .collect::<Vec<_>>();
    matches.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    let (_, _, latest) = matches.pop()?;
    Some(latest)
}

pub fn find_latest_codex_app_dir_from_roots(roots: &[PathBuf]) -> Option<PathBuf> {
    roots
        .iter()
        .filter_map(|root| find_latest_codex_app_dir(root))
        .max_by(compare_app_dir_candidates)
}

pub fn find_latest_codex_app_dir_default() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        // 注册信息是 Store 当前状态的权威来源；查询失败时再退回目录扫描。
        if let Ok(Some(appx)) = find_latest_codex_app_dir_from_appx_package(None) {
            return Some(appx);
        }
        windows_app_package_roots()
            .iter()
            .filter_map(|root| find_latest_codex_app_dir(root))
            .max_by(compare_app_dir_candidates)
    }

    #[cfg(target_os = "macos")]
    {
        find_macos_codex_app_default()
    }

    #[cfg(target_os = "linux")]
    {
        find_linux_codex_app_default()
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        None
    }

}
#[cfg(windows)]
fn find_latest_codex_app_dir_from_appx_package(
    saved: Option<&Path>,
) -> anyhow::Result<Option<PathBuf>> {
    Ok(select_registered_host(registered_windows_packages()?, saved))
}

#[cfg(windows)]
fn select_registered_host(
    packages: Vec<RegisteredWindowsPackage>,
    saved: Option<&Path>,
) -> Option<PathBuf> {
    // A valid explicit preference is scoped to a single package family.
    // Do not switch between Codex, Beta and ChatGPT on each recheck.
    let family = |name: &str| {
        codex_package_parts(name)
            .map(|(spec, _, publisher)| (spec.identity, publisher.to_ascii_lowercase()))
    };
    let preferred = saved
        .and_then(package_name_from_app_dir)
        .and_then(|name| family(&name));
    packages
        .into_iter()
        .filter(|package| {
            family(&package.full_name)
                .is_some_and(|candidate| preferred.as_ref().is_none_or(|p| p == &candidate))
        })
        .filter_map(|package| normalize_codex_app_path(&package.install_location))
        .max_by(compare_app_dir_candidates)
}

#[cfg(windows)]
pub(crate) fn registered_windows_packages() -> anyhow::Result<Vec<RegisteredWindowsPackage>> {
    // AppX 包在 Codex 更新后会改变 full name 和安装目录，不能跨启动周期缓存。
    query_registered_windows_packages()
}

#[cfg(windows)]
fn query_registered_windows_packages() -> anyhow::Result<Vec<RegisteredWindowsPackage>> {
    let mut packages = Vec::new();
    for family_name in OPENAI_PACKAGE_FAMILY_NAMES {
        for full_name in package_full_names_for_family(family_name)? {
            let install_location = package_path_by_full_name(&full_name)
                .with_context(|| format!("failed to resolve registered package {full_name}"))?;
            packages.push(RegisteredWindowsPackage {
                full_name,
                install_location,
            });
        }
    }
    Ok(packages)
}

#[cfg(windows)]
fn package_full_names_for_family(family_name: &str) -> anyhow::Result<Vec<String>> {
    use windows::Win32::Foundation::{
        APPMODEL_ERROR_NO_PACKAGE, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS,
    };
    use windows::Win32::Storage::Packaging::Appx::GetPackagesByPackageFamily;
    use windows::core::{PCWSTR, PWSTR};

    let family = family_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut count = 0u32;
    let mut buffer_length = 0u32;
    let first = unsafe {
        GetPackagesByPackageFamily(
            PCWSTR(family.as_ptr()),
            &mut count,
            None,
            &mut buffer_length,
            PWSTR(std::ptr::null_mut()),
        )
    };
    if first == APPMODEL_ERROR_NO_PACKAGE || (first == ERROR_SUCCESS && count == 0) {
        return Ok(Vec::new());
    }
    if first != ERROR_INSUFFICIENT_BUFFER {
        bail!("GetPackagesByPackageFamily failed with {}", first.0);
    }

    let mut pointers = vec![PWSTR(std::ptr::null_mut()); count as usize];
    let mut buffer = vec![0u16; buffer_length as usize];
    let status = unsafe {
        GetPackagesByPackageFamily(
            PCWSTR(family.as_ptr()),
            &mut count,
            Some(pointers.as_mut_ptr()),
            &mut buffer_length,
            PWSTR(buffer.as_mut_ptr()),
        )
    };
    if status != ERROR_SUCCESS {
        bail!("GetPackagesByPackageFamily failed with {}", status.0);
    }
    buffer.truncate(buffer_length as usize);
    buffer
        .split(|value| *value == 0)
        .filter(|value| !value.is_empty())
        .map(|value| String::from_utf16(value).context("invalid package full name"))
        .collect()
}

#[cfg(windows)]
fn package_path_by_full_name(full_name: &str) -> anyhow::Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
    use windows::Win32::Storage::Packaging::Appx::GetPackagePathByFullName;
    use windows::core::{PCWSTR, PWSTR};

    let full_name = full_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut path_length = 0u32;
    let first = unsafe {
        GetPackagePathByFullName(
            PCWSTR(full_name.as_ptr()),
            &mut path_length,
            PWSTR(std::ptr::null_mut()),
        )
    };
    if first != ERROR_INSUFFICIENT_BUFFER {
        bail!("GetPackagePathByFullName failed with {}", first.0);
    }
    let mut path = vec![0u16; path_length as usize];
    let status = unsafe {
        GetPackagePathByFullName(
            PCWSTR(full_name.as_ptr()),
            &mut path_length,
            PWSTR(path.as_mut_ptr()),
        )
    };
    if status != ERROR_SUCCESS {
        bail!("GetPackagePathByFullName failed with {}", status.0);
    }
    let end = path
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(path.len());
    Ok(PathBuf::from(OsString::from_wide(&path[..end])))
}

#[cfg(windows)]
fn windows_app_package_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        roots.push(PathBuf::from(program_files).join("WindowsApps"));
    }
    if let Some(program_files) = std::env::var_os("ProgramW6432") {
        roots.push(PathBuf::from(program_files).join("WindowsApps"));
    }
    roots.push(PathBuf::from(r"C:\Program Files\WindowsApps"));
    roots.sort();
    roots.dedup();
    roots
}

pub fn user_data_candidates() -> Vec<PathBuf> {
    user_data_candidates_from(
        std::env::var_os("LOCALAPPDATA").as_deref().map(Path::new),
        std::env::var_os("APPDATA").as_deref().map(Path::new),
    )
}

pub fn user_data_candidates_from(local: Option<&Path>, roaming: Option<&Path>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(local) = local {
        append_user_data_variants(&mut candidates, local);
    }
    if let Some(roaming) = roaming {
        append_user_data_variants(&mut candidates, roaming);
    }
    candidates
}

pub(crate) fn is_macos_codex_bundle_identifier(identifier: &str) -> bool {
    matches!(
        identifier,
        "com.openai.codex" | "com.openai.codex.dev" | "com.openai.codex.beta"
    )
}

pub(crate) fn is_macos_codex_main_executable(name: &str) -> bool {
    matches!(name, "Codex" | "Codex Dev" | "ChatGPT" | "ChatGPT Dev")
}

fn macos_metadata(app: &Path) -> Option<plist::Dictionary> {
    let file = app.join("Contents/Info.plist");
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 4 * 1024 * 1024 {
        return None;
    }
    // Both XML and binary Info.plist are used by desktop bundles.
    plist::Value::from_file(file).ok()?.into_dictionary()
}

fn macos_host_rank(app: &Path) -> Option<(bool, bool, Vec<u32>, bool)> {
    let info = macos_metadata(app)?;
    let id = info.get("CFBundleIdentifier")?.as_string()?;
    let name = info.get("CFBundleExecutable")?.as_string()?;
    if !is_macos_codex_bundle_identifier(id)
        || !is_macos_codex_main_executable(name)
        || !app.join("Contents/MacOS").join(name).is_file()
    {
        return None;
    }
    let version = info
        .get("CFBundleShortVersionString")
        .or_else(|| info.get("CFBundleVersion"))
        .and_then(plist::Value::as_string)
        .unwrap_or_default()
        .split('.')
        .map_while(|n| n.parse::<u32>().ok())
        .collect();
    Some((
        id == "com.openai.codex",
        name.starts_with("ChatGPT"),
        version,
        find_bundled_codex_cli(app).is_some(),
    ))
}

pub fn find_macos_codex_app(search_roots: &[PathBuf]) -> Option<PathBuf> {
    // Keep search shallow. A renamed bundle is identified by its metadata,
    // never by a substring of the filename. Earlier roots win equal scores.
    let mut best = None;
    for root in search_roots {
        let mut candidates = if root.extension() == Some(OsStr::new("app")) {
            vec![root.clone()]
        } else {
            let Ok(entries) = std::fs::read_dir(root) else {
                continue;
            };
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|p| p.extension() == Some(OsStr::new("app")))
                .collect()
        };
        candidates.sort_by_key(|path| {
            (
                path.file_name() != Some(OsStr::new("ChatGPT.app")),
                path.clone(),
            )
        });
        for candidate in candidates {
            if is_codex_plus_plus_path(&candidate) {
                continue;
            }
            let Some(rank) = macos_host_rank(&candidate) else {
                continue;
            };
            if best.as_ref().is_none_or(|(current, _)| rank > *current) {
                best = Some((rank, candidate));
            }
        }
    }
    best.map(|(_, app)| app)
}

pub fn find_macos_codex_app_default() -> Option<PathBuf> {
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf()) {
        roots.push(home.join("Applications"));
    }
    find_macos_codex_app(&roots)
}


pub fn find_linux_codex_app(search_roots: &[PathBuf]) -> Option<PathBuf> {
    for root in search_roots {
        for candidate in linux_app_candidates(root) {
            if let Some(app_dir) = normalize_codex_app_path(&candidate) {
                return Some(app_dir);
            }
        }
    }
    None
}

fn linux_app_candidates(root: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    // 直接匹配应用目录（仅在目录实际存在时推入）
    for name in &["ChatGPT", "chatgpt", "Codex", "codex"] {
        let app_dir = root.join(name);
        if app_dir.is_dir() {
            candidates.push(app_dir.clone());
            let app_sub = app_dir.join("app");
            if app_sub.is_dir() {
                candidates.push(app_sub);
            }
        }
    }
    // 扫描根目录下的一级子目录，查找包含可执行文件的 app 目录
    // 例如：/usr/lib/chatgpt/ChatGPT（可执行文件直接在子目录中）
    #[cfg(target_os = "linux")]
    {
        if root.is_dir() {
            if let Ok(entries) = std::fs::read_dir(root) {
                for entry in entries.filter_map(|e| e.ok()) {
                    let path = entry.path();
                    if !path.is_dir() {
                        continue;
                    }
                    let name = path.file_name().and_then(OsStr::to_str);
                    if let Some(name) = name {
                        let lower = name.to_ascii_lowercase();
                        if lower == "chatgpt" || lower == "codex" || lower == "codex-beta" {
                            candidates.push(path.clone());
                            // 也检查该子目录的 app 子目录（AppDir 结构）
                            let app_sub = path.join("app");
                            if app_sub.is_dir() {
                                candidates.push(app_sub);
                            }
                        }
                    }
                }
            }
        }
    }
    candidates
}

pub fn find_linux_codex_app_default() -> Option<PathBuf> {
    let home = directories::BaseDirs::new();
    let mut roots = Vec::new();
    // 系统级（官方 deb 默认安装在 /usr/lib/chatgpt）
    roots.push(PathBuf::from("/usr/lib"));
    roots.push(PathBuf::from("/opt"));
    // 用户级
    if let Some(h) = home {
        roots.push(h.home_dir().join("Applications"));
        roots.push(h.home_dir().join(".local").join("share"));
    }
    find_linux_codex_app(&roots)
}

pub fn resolve_codex_app_dir(app_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(app_dir) = app_dir {
        return normalize_codex_app_path(app_dir);
    }
    if cfg!(target_os = "macos") {
        return find_macos_codex_app_default();
    }
    #[cfg(target_os = "linux")]
    {
        return find_linux_codex_app_default();
    }
    // Windows: try MS Store version first, then standalone install
    find_latest_codex_app_dir_default().or_else(|| find_standalone_codex_app_dir())
}

/// Portable/standalone installs are outside the Microsoft Store catalog.
/// Check the normal per-user and machine locations, not the entire disk.
pub fn find_standalone_codex_app_dir() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let mut roots = Vec::new();
    if let Some(local) = local {
        roots.extend([local.join("Programs"), local]);
    }
    roots.extend(
        ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from),
    );
    standalone_in_roots(&roots)
}

fn standalone_in_roots(roots: &[PathBuf]) -> Option<PathBuf> {
    for name in ["ChatGPT", "Codex"] {
        for root in roots {
            for base in [root.join("OpenAI").join(name), root.join(name)] {
                for dir in [base.join("current"), base.clone(), base.join("bin")] {
                    if let Some(path) = normalize_codex_app_path(&dir) {
                        return Some(path);
                    }
                }
            }
        }
    }
    None
}

pub fn resolve_codex_app_dir_with_saved(
    app_dir: Option<&Path>,
    saved_app_path: Option<&str>,
) -> Option<PathBuf> {
    if let Some(app_dir) = app_dir {
        // 显式 --app-path 仅接受有效 Codex 应用；无效时不回退，避免静默启动错误目录
        return normalize_codex_app_path(app_dir);
    }
    if let Some(saved) = saved_app_path
        .map(str::trim)
        .filter(|saved| !saved.is_empty())
    {
        // 已保存路径无效（例如误选 Codex++）时回退自动探测
        if let Some(path) = normalize_codex_app_path(Path::new(saved)) {
            #[cfg(windows)]
            if is_codex_store_package_dir(&path) {
                // Only look for updates in the selected Store family.
                let current = find_latest_codex_app_dir_from_appx_package(Some(&path));
                return Some(resolve_saved_store_path(path, current));
            }
            return Some(path);
        }
    }
    resolve_codex_app_dir(None)
}

#[cfg(windows)]
fn resolve_saved_store_path(
    saved_path: PathBuf,
    current: anyhow::Result<Option<PathBuf>>,
) -> PathBuf {
    match current {
        Ok(Some(current)) => current,
        Ok(None) | Err(_) => saved_path,
    }
}

/// Use the same confirmation rule in the Manager and the desktop shortcut.
pub fn saved_host_changed(saved: Option<&str>, detected: Option<&Path>) -> bool {
    saved
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|path| {
            let old = normalize_codex_app_path(Path::new(path));
            old.is_none() || old.as_deref() != detected
        })
}

pub fn normalize_codex_app_path(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }

    // 拒绝把 Codex++ 管理工具安装目录误当成 Codex 桌面应用
    if is_codex_plus_plus_path(path) {
        return None;
    }

    if !path.exists() {
        return None;
    }

    if path.extension() == Some(OsStr::new("app")) {
        return macos_host_rank(path).map(|_| path.to_path_buf());
    }

    // Do not treat a binary inside any .app, or the embedded CLI, as a
    // separate standalone host when a user selects the wrong folder.
    if path
        .ancestors()
        .any(|dir| dir.extension() == Some(OsStr::new("app")))
    {
        return None;
    }

    if path.is_file() {
        // 任意普通文件或可执行文件自身不再视为应用根；仅当父目录已是合法 Codex 目录时取父路径
        let parent = path.parent()?;
        let name = path.file_name()?.to_str()?;
        if !is_supported_app_executable_name(name) {
            return None;
        }
        return normalize_codex_app_path(parent);
    }

    if let Some(spec) = package_spec_from_path(path) {
        return package_entry_dir(path, spec);
    }

    [path.to_path_buf(), path.join("app")]
        .into_iter()
        .find(|dir| standalone_desktop(dir))
}

pub(crate) fn has_codex_component(dir: &Path) -> bool {
    find_bundled_codex_cli(dir).is_some()
        || dir.join("resources/codex-code-mode-host.exe").is_file()
}

fn standalone_desktop(dir: &Path) -> bool {
    if dir
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("resources"))
    {
        return false;
    }
    let Some(exe) = executable_in_dir(dir) else {
        return false;
    };
    #[cfg(target_os = "linux")]
    if exe.extension().is_none() {
        return true;
    }
    // A bare CLI, the old ChatGPT Classic client, and the desktop host can
    // have the same executable name. Require actual desktop resources.
    let desktop = dir.join("resources/app.asar").is_file() || dir.join("resources.pak").is_file();
    let codex = exe
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("Codex.exe"));
    desktop && (codex || has_codex_component(dir))
}

/// Codex++ 管理控制台/安装根，绝不能当作 OpenAI Codex 桌面应用。
fn is_codex_plus_plus_path(path: &Path) -> bool {
    for ancestor in path.ancestors() {
        let Some(name) = ancestor.file_name() else {
            continue;
        };
        let Some(name) = name.to_str() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower == "codex++"
            || lower == "codexplusplus"
            || lower == "codex-plus-plus"
            || lower.contains("codex-plus-manager")
            || lower == "z8 codex"
            || lower == "z8-codex"
            // A workspace named z8-codex-* can contain an independent
            // desktop installation. Still reject the actual portable root.
            || (lower.starts_with("z8-codex")
                && (ancestor == path
                    || ancestor.join("z8-codex.exe").is_file()
                    || ancestor.join("z8-codex-manager.exe").is_file()))
        {
            return true;
        }
    }
    let normalized = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    normalized.contains("\\programs\\codex++")
        || normalized.contains("\\codex++\\")
        || normalized.ends_with("\\codex++")
}

fn is_codex_store_package_dir(path: &Path) -> bool {
    package_spec_from_path(path).is_some()
}

pub fn build_codex_executable(app_dir: &Path) -> PathBuf {
    if app_dir.extension() == Some(OsStr::new("app")) {
        let macos_dir = app_dir.join("Contents").join("MacOS");
        if let Some(executable) = macos_app_plist_value(app_dir, "CFBundleExecutable")
            .filter(|value| !value.contains('/') && !value.contains('\\'))
        {
            return macos_dir.join(executable);
        }
        return macos_dir.join("Codex");
    }
    if let Some(executable) = executable_in_dir(app_dir) {
        return executable;
    }
    if let Some(spec) = package_spec_from_path(app_dir) {
        return app_dir.join(spec.executable_names[0]);
    }
    #[cfg(target_os = "linux")]
    {
        app_dir.join("ChatGPT")
    }
    #[cfg(not(target_os = "linux"))]
    {
        app_dir.join("Codex.exe")
    }
}

pub fn find_bundled_codex_cli(app_dir: &Path) -> Option<PathBuf> {
    let candidates = if app_dir.extension() == Some(OsStr::new("app")) {
        vec![app_dir.join("Contents").join("Resources").join("codex")]
    } else {
        vec![
            app_dir.join("resources").join("codex.exe"),
            app_dir.join("Resources").join("codex.exe"),
            app_dir.join("resources").join("codex"),
            app_dir.join("Resources").join("codex"),
        ]
    };
    candidates.into_iter().find(|candidate| candidate.is_file())
}

pub fn codex_app_version(app_dir: &Path) -> Option<String> {
    if app_dir.extension() == Some(OsStr::new("app")) {
        return macos_app_version(app_dir);
    }
    let package_dir = if app_dir
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.eq_ignore_ascii_case("app"))
    {
        app_dir.parent()?
    } else {
        app_dir
    };
    codex_package_version(package_dir)
        .or_else(|| codex_directory_version(package_dir))
        .or_else(|| codex_directory_version(app_dir))
        .or_else(|| codex_version_file(package_dir))
        .or_else(|| codex_version_file(app_dir))
}

pub fn packaged_app_user_model_id(app_dir: &Path) -> Option<String> {
    let package_name = package_name_from_app_dir(app_dir)?;
    let (spec, _, publisher_id) = codex_package_parts(&package_name)?;
    if publisher_id.is_empty() {
        return None;
    }
    // The Store package can change its Application Id independently of the
    // package identity. Prefer the manifest value so AUMID activation follows
    // the installed app; retain the historical fallback for incomplete test
    // fixtures and older packages.
    let app_id = packaged_manifest_app_id(app_dir).unwrap_or_else(|| spec.app_id.to_string());
    Some(format!("{}_{publisher_id}!{app_id}", spec.identity))
}

fn packaged_manifest_app_id(app_dir: &Path) -> Option<String> {
    let package_dir = if app_dir
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.eq_ignore_ascii_case("app"))
    {
        app_dir.parent()?
    } else {
        app_dir
    };
    let manifest = std::fs::read_to_string(package_dir.join("AppxManifest.xml")).ok()?;
    manifest_first_application_id(&manifest)
}

fn manifest_first_application_id(manifest: &str) -> Option<String> {
    let mut rest = manifest;
    while let Some(pos) = rest.find("<Application") {
        rest = &rest[pos + "<Application".len()..];
        // Skip the <Applications> container and inspect actual application tags.
        if !rest.chars().next().is_some_and(char::is_whitespace) {
            continue;
        }
        let tag_end = rest.find('>')?;
        if let Some(id) = xml_attribute_value(&rest[..tag_end], "Id") {
            return Some(id);
        }
        rest = &rest[tag_end..];
    }
    None
}

fn xml_attribute_value(tag: &str, name: &str) -> Option<String> {
    for segment in tag.split_whitespace() {
        let Some((attribute, value)) = segment.split_once('=') else {
            continue;
        };
        if attribute == name {
            return Some(value.trim_matches('"').trim_matches('\'').to_string());
        }
    }
    None
}

fn package_name_from_app_dir(app_dir: &Path) -> Option<String> {
    let path = app_dir.to_string_lossy().replace('\\', "/");
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let mut package_name = parts.next_back()?;
    if package_name.eq_ignore_ascii_case("app") {
        package_name = parts.next_back()?;
    }
    Some(package_name.to_string())
}

fn codex_package_version(package_dir: &Path) -> Option<String> {
    let path = package_dir.to_string_lossy().replace('\\', "/");
    let name = path
        .split('/')
        .rev()
        .find(|part| codex_package_parts(part).is_some())?;
    let (_, version, _) = codex_package_parts(name)?;
    if version.is_empty() {
        None
    } else {
        Some(version.to_string())
    }
}

fn codex_directory_version(app_dir: &Path) -> Option<String> {
    directory_version(app_dir).or_else(|| {
        app_dir
            .canonicalize()
            .ok()
            .and_then(|path| directory_version(&path))
    })
}

fn directory_version(path: &Path) -> Option<String> {
    let version = path.file_name()?.to_str()?;
    if is_version_like(version) {
        Some(version.to_string())
    } else {
        None
    }
}

fn is_version_like(version: &str) -> bool {
    let mut parts = version.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || !first.chars().all(|ch| ch.is_ascii_digit()) {
        return false;
    }
    let mut count = 1;
    for part in parts {
        if part.is_empty() || !part.chars().all(|ch| ch.is_ascii_digit()) {
            return false;
        }
        count += 1;
    }
    count >= 2
}

fn codex_version_file(app_dir: &Path) -> Option<String> {
    let version = std::fs::read_to_string(app_dir.join("version")).ok()?;
    let version = version.trim();
    if version.is_empty() {
        None
    } else {
        Some(version.to_string())
    }
}

fn macos_app_version(app_dir: &Path) -> Option<String> {
    macos_app_plist_value(app_dir, "CFBundleShortVersionString")
        .or_else(|| macos_app_plist_value(app_dir, "CFBundleVersion"))
}

pub(crate) fn macos_app_plist_value(app_dir: &Path, key: &str) -> Option<String> {
    let info = macos_metadata(app_dir)?;
    let value = info.get(key)?.as_string()?.trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn append_user_data_variants(candidates: &mut Vec<PathBuf>, base: &Path) {
    candidates.push(base.join("OpenAI").join("ChatGPT"));
    candidates.push(base.join("OpenAI.ChatGPT-Desktop"));
    candidates.push(base.join("ChatGPT"));
    candidates.push(base.join("OpenAI").join("Codex"));
    candidates.push(base.join("OpenAI.Codex"));
    candidates.push(base.join("Codex"));
}

fn version_tuple(path: &Path) -> Option<Vec<u32>> {
    let name = path.file_name()?.to_str()?;
    let (_, version, _) = codex_package_parts(name)?;
    let parts = version
        .split('.')
        .map(str::parse::<u32>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if parts.is_empty() { None } else { Some(parts) }
}

pub(crate) fn is_supported_windows_app_package_name(package_name: &str) -> bool {
    codex_package_parts(package_name).is_some()
}

pub(crate) fn is_supported_app_executable_name(name: &str) -> bool {
    // Windows
    if name.eq_ignore_ascii_case("Codex.exe") || name.eq_ignore_ascii_case("ChatGPT.exe") {
        return true;
    }
    // Linux（无扩展名）
    #[cfg(target_os = "linux")]
    {
        if name.eq_ignore_ascii_case("Codex") || name.eq_ignore_ascii_case("ChatGPT") {
            return true;
        }
    }
    false
}

fn package_spec_from_path(path: &Path) -> Option<AppPackageSpec> {
    let package_name = package_name_from_app_dir(path)?;
    let (spec, _, _) = codex_package_parts(&package_name)?;
    Some(spec)
}

fn compare_app_dir_candidates(left: &PathBuf, right: &PathBuf) -> std::cmp::Ordering {
    app_dir_sort_key(left).cmp(&app_dir_sort_key(right))
}

fn app_dir_sort_key(app_dir: &Path) -> Option<(u8, Vec<u32>)> {
    let spec = package_spec_from_path(app_dir)?;
    let package_dir = if app_dir
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.eq_ignore_ascii_case("app"))
    {
        app_dir.parent().unwrap_or(app_dir)
    } else {
        app_dir
    };
    Some((spec.priority, version_tuple(package_dir)?))
}

fn package_entry_dir(package_dir: &Path, spec: AppPackageSpec) -> Option<PathBuf> {
    // OpenAI.ChatGPT-Desktop is ambiguous. A Classic-only package cannot
    // satisfy the host gate even if the user selects its executable by hand.
    let ambiguous = spec.identity == "OpenAI.ChatGPT-Desktop";
    for dir in [package_dir.join("app"), package_dir.to_path_buf()] {
        if !dir.is_dir() {
            continue;
        }
        if executable_in_dir(&dir).is_some() {
            if !ambiguous || has_codex_component(&dir) {
                return Some(dir);
            }
        } else if !ambiguous
            && spec.executable_names.iter().any(|name| {
                dir.join(name)
                    .metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
            })
        {
            // WindowsApps may allow package activation but deny file reads.
            return Some(dir);
        }
    }
    None
}

fn executable_in_dir(dir: &Path) -> Option<PathBuf> {
    let names: &[&str] = if let Some(spec) = package_spec_from_path(dir) {
        spec.executable_names
    } else {
        #[cfg(target_os = "linux")]
        { LINUX_CODEX_EXECUTABLES }
        #[cfg(not(target_os = "linux"))]
        { STANDALONE_CODEX_EXECUTABLES }
    };
    for name in names {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn codex_package_parts(package_name: &str) -> Option<(AppPackageSpec, &str, &str)> {
    for spec in APP_PACKAGE_SPECS {
        let Some(rest) = strip_prefix_ignore_ascii_case(package_name, spec.identity) else {
            continue;
        };
        let Some(rest) = rest.strip_prefix('_') else {
            continue;
        };
        let Some((version, rest)) = rest.split_once('_') else {
            continue;
        };
        // MSIX full name 的 resource id 可能为 `~`，例如
        // `Name_1.2.3.0_neutral_~_publisher`; 也兼容无 resource id 时的 `x64__publisher`。
        let Some((_, publisher_id)) = rest.rsplit_once('_') else {
            continue;
        };
        if publisher_id.is_empty() {
            continue;
        }
        return Some((*spec, version, publisher_id));
    }
    None
}

fn strip_prefix_ignore_ascii_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    // A localized directory name need not have a UTF-8 boundary at this offset.
    let (head, rest) = value.split_at_checked(prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then_some(rest)
}

#[cfg(all(test, windows))]
mod tests {
    use super::resolve_saved_store_path;
    use std::path::PathBuf;

    #[test]
    fn valid_store_choice_survives_another_family_being_installed() {
        use super::{RegisteredWindowsPackage, select_registered_host};
        let tmp = tempfile::tempdir().unwrap();
        let install = |name: &str| {
            let install_location = tmp.path().join(name);
            let app = install_location.join("app");
            std::fs::create_dir_all(app.join("resources")).unwrap();
            std::fs::write(app.join("ChatGPT.exe"), "").unwrap();
            std::fs::write(app.join("resources/codex.exe"), "").unwrap();
            RegisteredWindowsPackage {
                full_name: name.to_owned(),
                install_location,
            }
        };
        let old = install("OpenAI.Codex_26.1.0.0_x64__abc").install_location.join("app");
        let update = install("OpenAI.Codex_26.2.0.0_x64__abc");
        let other = install("OpenAI.ChatGPT-Desktop_26.3.0.0_x64__abc");
        let new_app = update.install_location.join("app");
        let packages = vec![update, other.clone()];
        assert_eq!(
            select_registered_host(packages.clone(), None),
            Some(other.install_location.join("app"))
        );
        assert_eq!(
            select_registered_host(packages.clone(), Some(&old)),
            Some(new_app.clone())
        );
        assert_eq!(
            select_registered_host(packages, Some(&new_app)),
            Some(new_app.clone())
        );
        let unrelated = install("OpenAI.Codex_26.4.0.0_x64__other");
        let current = select_registered_host(vec![other, unrelated], Some(&old));
        assert_eq!(resolve_saved_store_path(old.clone(), Ok(current)), old);
    }

    #[test]
    fn saved_store_path_prefers_current_registered_package() {
        let saved = PathBuf::from(r"C:\old\app");
        let current = PathBuf::from(r"C:\new\app");
        assert_eq!(
            resolve_saved_store_path(saved, Ok(Some(current.clone()))),
            current
        );
    }

    #[test]
    fn saved_store_path_falls_back_when_registration_is_unavailable() {
        let saved = PathBuf::from(r"C:\old\app");
        assert_eq!(resolve_saved_store_path(saved.clone(), Ok(None)), saved);
        assert_eq!(
            resolve_saved_store_path(saved.clone(), Err(anyhow::anyhow!("query failed"))),
            saved
        );
    }
}

#[cfg(test)]
mod desktop_discovery_tests {
    use super::*;

    #[test]
    fn standalone_finds_renamed_install_but_not_a_bare_cli() {
        let tmp = tempfile::tempdir().unwrap();
        let roots = [tmp.path().to_path_buf()];
        let cli = tmp.path().join("OpenAI/Codex/bin");
        std::fs::create_dir_all(&cli).unwrap();
        std::fs::write(cli.join("codex.exe"), "").unwrap();
        assert!(standalone_in_roots(&roots).is_none());
        let current = tmp.path().join("OpenAI/ChatGPT/current");
        std::fs::create_dir_all(current.join("resources")).unwrap();
        for file in ["ChatGPT.exe", "resources/codex.exe", "resources/app.asar"] {
            std::fs::write(current.join(file), "").unwrap();
        }
        assert_eq!(standalone_in_roots(&roots), Some(current.clone()));
        assert!(saved_host_changed(cli.to_str(), Some(&current)));
        assert!(!saved_host_changed(current.to_str(), Some(&current)));
        assert!(!saved_host_changed(None, Some(&current)));
    }

    #[test]
    fn localized_portable_directory_does_not_require_a_package_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("原来安装的桌面应用");
        std::fs::create_dir_all(app.join("resources")).unwrap();
        std::fs::write(app.join("Codex.exe"), "").unwrap();
        std::fs::write(app.join("resources/app.asar"), "").unwrap();
        assert_eq!(normalize_codex_app_path(&app).as_ref(), Some(&app));
        assert!(!saved_host_changed(app.to_str(), Some(&app)));
    }
}
