#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--z8-prepare-launch")) {
        // Desktop shortcut preflight must never display an authorization dialog.
        // On failure the launcher opens the interactive Manager instead.
        let ready = codex_plus_core::z8_secure_store::without_keychain_dialogs(|| {
            codex_plus_manager_lib::z8_commands::ensure_z8_provider_applied_for_launch().is_ok()
        });
        std::process::exit(if ready == Some(true) { 0 } else { 1 });
    }
    for arg in std::env::args() {
        if arg.starts_with("codexplusplus://session") {
            if codex_plus_manager_lib::handle_session_share_url(&arg) {
                codex_plus_manager_lib::focus_existing_manager_window();
            }
        } else if arg.starts_with("codexplusplus://") {
            match codex_plus_core::provider_import::save_pending_provider_import_from_url(&arg) {
                Ok(request) => {
                    let _ = codex_plus_core::diagnostic_log::append_diagnostic_log(
                        "manager.provider_import_url.pending",
                        serde_json::json!({
                            "name": request.name,
                            "baseUrl": request.base_url
                        }),
                    );
                    codex_plus_manager_lib::focus_existing_manager_window();
                }
                Err(error) => {
                    let _ = codex_plus_core::diagnostic_log::append_diagnostic_log(
                        "manager.provider_import_url.failed",
                        serde_json::json!({
                            "error": error.to_string()
                        }),
                    );
                }
            }
        }
    }
    if std::env::args().any(|arg| arg == "--show-update") {
        unsafe {
            std::env::set_var("CODEX_PLUS_SHOW_UPDATE", "1");
        }
    }
    codex_plus_manager_lib::run();
}
