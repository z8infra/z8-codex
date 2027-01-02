use super::*;
fn user(ws: &str) -> Account {
    Account::from_read(
        &json!({"account":{"type":"chatgpt","email":"person@example.invalid",
 "workspaceName":ws,"planType":"plus","ignored":"unwanted-field"},"userId":"user-example"}),
        &uuid(),
        false,
    )
    .unwrap()
}
#[test]
fn same_email_different_workspaces_are_independent() {
    let mut s = Index::default();
    let a = user("A");
    let id = a.id.clone();
    s.insert(a, None).unwrap();
    s.selected = Some(id.clone());
    s.insert(user("B"), None).unwrap();
    assert_eq!(s.accounts.len(), 2);
    assert_eq!(s.selected.as_ref(), Some(&id));
    assert!(s.insert(user("A"), None).is_err());
    assert!(s.insert(user("B"), Some(&id)).is_err());
    assert_eq!(s.get(&id).unwrap().workspace.as_deref(), Some("A"));
}
#[test]
fn refresh_preserves_metadata_and_does_not_activate() {
    let mut a = user("A");
    a.note = "work".into();
    a.pinned = true;
    a.expired = true;
    let id = a.id.clone();
    let old = a.home.clone();
    let mut s = Index::default();
    s.insert(a, None).unwrap();
    let mut other = user("A");
    other.user_id = Some("different-user".into());
    assert!(s.insert(other, Some(&id)).is_err());
    s.insert(user("A"), Some(&id)).unwrap();
    let current = s.get(&id).unwrap();
    assert!(current.pinned && !current.expired);
    assert_ne!(current.home, old);
    assert_eq!(current.note, "work");
    assert!(s.selected.is_none());
}
#[test]
fn imported_link_is_single_and_idempotent() {
    let mut s = Index::default();
    let mut a = user("A");
    a.local = true;
    let id = a.id.clone();
    s.insert(a.clone(), None).unwrap();
    s.insert(a.clone(), None).unwrap();
    assert_eq!(s.accounts.len(), 1);
    assert!(s.get(&id).unwrap().local);
    a.workspace = Some("changed".into());
    assert!(s.insert(a, None).is_err());
}
#[test]
fn quota_uses_codex_bucket_and_actual_windows() {
    let q = limits(
        &json!({"rateLimits":{"primary":{"usedPercent":90}},"rateLimitsByLimitId":{
 "codex":{"primary":{"usedPercent":12.5,"windowDurationMins":300,"resetsAt":1730947200},
 "secondary":{"usedPercent":110,"windowDurationMins":10080}}}}),
    );
    assert_eq!(q.len(), 2);
    assert_eq!(q[0].remaining, 87.5);
    assert_eq!(q[1].remaining, 0.);
    assert_eq!(q[0].reset, Some(1730947200));
    assert_eq!(q[1].minutes, Some(10080));
    assert!(limits(&json!({"rateLimits":{"primary":null}})).is_empty());
    assert_eq!(
        limits(&json!({"rateLimits":{"primary":{"usedPercent":50}}}))[0].minutes,
        None
    );
}
#[test]
fn managed_homes_require_native_storage_and_reject_provider_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let config = path.join("config.toml");
    assert!(validate_home(path, false).is_err());
    for value in [
        "cli_auth_credentials_store='file'",
        "model_provider='z8'",
        "chatgpt_base_url='https://example.invalid'",
        "[model_providers.openai]\nname='other'",
    ] {
        fs::write(&config, value).unwrap();
        assert!(validate_home(path, false).is_err());
        if !value.starts_with("cli_") {
            assert!(validate_home(path, true).is_err());
        }
    }
    fs::write(&config, "cli_auth_credentials_store='keyring'").unwrap();
    assert!(validate_home(path, false).is_ok());
    fs::write(path.join("auth.json"), "{}").unwrap();
    assert!(validate_home(path, false).is_err());
}
#[test]
fn non_chatgpt_or_missing_identity_cannot_enter_the_index() {
    for data in [
        json!({"account":{"type":"apiKey","email":"a"}}),
        json!({"account":null}),
        json!({"account":{"type":"chatgpt","email":null}}),
    ] {
        assert!(Account::from_read(&data, &uuid(), true).is_err());
    }
}
#[test]
fn failed_transaction_or_invalid_profile_does_not_replace_index() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    update_in(dir.path(), |s| s.insert(user("one"), None)).unwrap();
    let original = fs::read(&path).unwrap();
    assert!(!String::from_utf8_lossy(&original).contains("unwanted-field"));
    assert!(
        update_in(dir.path(), |s| {
            s.accounts[0].home = "../escape".into();
            Ok(())
        })
        .is_err()
    );
    assert!(
        update_in(dir.path(), |s| {
            s.selected = Some(uuid());
            Ok(())
        })
        .is_err()
    );
    assert!(
        update_in(dir.path(), |s| {
            s.accounts.clear();
            anyhow::bail!("abort")
        })
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::write(&path, b"{").unwrap();
    assert!(update_in(dir.path(), |_| Ok(())).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"{");
}
#[test]
fn launch_environment_separates_profile_and_api_variables() {
    let command = runtime::command(Path::new("desktop"), Path::new("profile"));
    let vars: std::collections::HashMap<_, _> = command
        .get_envs()
        .map(|(k, v)| (k.to_str().unwrap(), v))
        .collect();
    assert_eq!(vars["CODEX_HOME"].unwrap(), "profile");
    for key in [
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "CODEX_API_KEY",
        "CODEX_ACCESS_TOKEN",
        "NODE_OPTIONS",
    ] {
        assert_eq!(vars[key], None);
    }
}
#[tokio::test]
#[ignore = "requires a signed desktop host; starts only its app-server under a fresh temporary home"]
async fn signed_host_empty_home_read() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("config.toml"),
        "cli_auth_credentials_store='keyring'\n",
    )
    .unwrap();
    let mut server = Server::start(dir.path(), false).await.unwrap();
    let response = server
        .request("account/read", json!({"refreshToken":false}))
        .await
        .unwrap();
    assert!(response["account"].is_null());
    assert!(!dir.path().join("auth.json").exists());
}

#[test]
fn workspace_ids_separate_identically_named_teams() {
    let mut one = user("Studio");
    one.workspace_id = Some("team-1".into());
    let mut two = user("Studio");
    two.workspace_id = Some("team-2".into());
    assert!(!one.matches(&two));
    let mut s = Index::default();
    s.insert(one.clone(), None).unwrap();
    s.insert(two, None).unwrap();
    one.workspace = Some("Studio New".into());
    assert!(s.accounts[0].matches(&one));
}
#[test]
fn duplicate_or_untrusted_home_never_replaces_existing_choice() {
    let mut a = user("A");
    let mut s = Index::default();
    s.insert(a.clone(), None).unwrap();
    a.id = uuid();
    s.accounts.push(a);
    assert!(s.validate().is_err());
    let mut a = user("B");
    a.home = "../../outside".into();
    assert!(a.path().is_err());
}
