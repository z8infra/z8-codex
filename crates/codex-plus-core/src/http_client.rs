use anyhow::Context;

fn apply_configured_ca_certificate(
    builder: reqwest::ClientBuilder,
) -> anyhow::Result<reqwest::ClientBuilder> {
    apply_ca_certificate(builder, std::env::var_os("CODEX_CA_CERTIFICATE"))
}

fn apply_ca_certificate(mut builder: reqwest::ClientBuilder, configured: Option<std::ffi::OsString>) -> anyhow::Result<reqwest::ClientBuilder> {
    let Some(value) = configured else {
        return Ok(builder);
    };
    let value = value.to_string_lossy().trim().to_string();
    if value.is_empty() {
        return Ok(builder);
    }
    let pem = if value.contains("BEGIN CERTIFICATE") {
        value.into_bytes()
    } else {
        std::fs::read(&value).with_context(|| {
            "读取 CODEX_CA_CERTIFICATE 指定的证书文件失败"
        })?
    };
    let certificates = reqwest::Certificate::from_pem_bundle(&pem)
        .context("CODEX_CA_CERTIFICATE 不是有效的 PEM 证书")?;
    anyhow::ensure!(!certificates.is_empty(), "CODEX_CA_CERTIFICATE 未包含证书");
    for certificate in certificates { builder = builder.add_root_certificate(certificate); }
    Ok(builder)
}

pub fn proxied_client(user_agent: &str) -> anyhow::Result<reqwest::Client> {
    let ua = if user_agent.trim().is_empty() {
        format!("CodexPlusPlus/{}", env!("CARGO_PKG_VERSION"))
    } else {
        user_agent.trim().to_string()
    };
    Ok(apply_configured_ca_certificate(reqwest::Client::builder().user_agent(ua))?.build()?)
}

/// VLM 专用 HTTP client（带超时）。
/// 不复用通用 proxied_client，避免 VLM 服务无响应时永久阻塞整个代理。
pub fn vlm_http_client() -> anyhow::Result<reqwest::Client> {
    vlm_http_client_with_timeout(
        std::time::Duration::from_secs(5),
        std::time::Duration::from_secs(30),
    )
}

pub(crate) fn vlm_http_client_with_timeout(
    connect: std::time::Duration,
    total: std::time::Duration,
) -> anyhow::Result<reqwest::Client> {
    Ok(apply_configured_ca_certificate(reqwest::Client::builder()
        .user_agent(format!("CodexPlusPlus-VLM/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(connect)
        .timeout(total))?
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absent_or_blank_ca_uses_normal_verification() {
        for value in [None, Some("  ".into())] { assert!(apply_ca_certificate(reqwest::Client::builder(), value).unwrap().build().is_ok()); }
    }
    #[test]
    fn missing_ca_file_is_rejected_without_exposing_path() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("missing-private-certificate.pem");
        let message = apply_ca_certificate(reqwest::Client::builder(), Some(path.as_os_str().into())).err().unwrap().to_string();
        assert!(!message.contains("missing-private-certificate"));
    }
    #[test]
    fn invalid_pem_is_rejected() {
        assert!(match apply_ca_certificate(reqwest::Client::builder(), Some("-----BEGIN CERTIFICATE-----\ninvalid\n-----END CERTIFICATE-----".into())) { Err(_) => true, Ok(builder) => builder.build().is_err() });
    }
}
