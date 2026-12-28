//! Process configuration, read once from the environment at startup.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use url::Url;

/// Where the server keeps its secrets (signing key, per-mailbox tokens).
#[derive(Debug, Clone)]
pub enum SecretsBackend {
    /// Azure Key Vault, authenticated with the ambient Azure identity
    /// (managed identity on Azure, `az login` on a workstation).
    KeyVault { vault_url: Url },
    /// One file per secret under a directory. Development only.
    File { dir: PathBuf },
}

/// How `main` configures the tracing subscriber. `PIDGE_MCP_LOG_FORMAT`,
/// default `json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// One JSON object per line, for Container Apps / Log Analytics.
    Json,
    /// `tracing-subscriber`'s human-readable default, for local development.
    Text,
}

/// Shared by [`Config::from_map`] and [`log_format_from_env`]: `None` (the
/// variable unset) defaults to `Json`; any value other than `json`/`text` is
/// a startup error naming it.
fn parse_log_format(value: Option<&str>) -> Result<LogFormat> {
    match value {
        None => Ok(LogFormat::Json),
        Some("json") => Ok(LogFormat::Json),
        Some("text") => Ok(LogFormat::Text),
        Some(other) => {
            bail!("PIDGE_MCP_LOG_FORMAT must be \"json\" or \"text\", got {other:?}")
        }
    }
}

/// `PIDGE_MCP_LOG_FORMAT`, read directly from the process environment so
/// `main` can pick the tracing subscriber before [`Config`] (which may
/// itself fail to load, and needs a subscriber installed to log that
/// failure) exists.
pub fn log_format_from_env() -> Result<LogFormat> {
    parse_log_format(std::env::var("PIDGE_MCP_LOG_FORMAT").ok().as_deref())
}

#[derive(Debug, Clone)]
pub struct Config {
    /// TCP port to listen on. `PORT`, default 8080.
    pub port: u16,
    /// The externally visible origin, e.g. `https://ca-pidge-mcp.example.azurecontainerapps.io`.
    /// Used as the OAuth issuer, the protected-resource identifier and the
    /// Microsoft redirect URI. `PIDGE_MCP_PUBLIC_URL`.
    pub public_url: Url,
    /// Lower-cased e-mail addresses allowed to sign in. `PIDGE_MCP_ALLOWED_EMAILS`, comma-separated.
    pub allowed_emails: HashSet<String>,
    pub secrets: SecretsBackend,
    /// The markitdown executable `mail_attachment` converts documents with.
    /// `PIDGE_MCP_MARKITDOWN`, default `markitdown` (looked up on `PATH`).
    pub markitdown: PathBuf,
    /// The `pdftotext` (poppler-utils) that reads PDFs, far faster than
    /// markitdown; without it markitdown reads them too.
    /// `PIDGE_MCP_PDFTOTEXT`, default `pdftotext` (looked up on `PATH`).
    pub pdftotext: PathBuf,
    /// The Python that has WeasyPrint, which makes a mail into a PDF.
    /// `PIDGE_MCP_PYTHON`, default `python3` (looked up on `PATH`).
    pub python: PathBuf,
    /// Additional `Host` values rmcp accepts, alongside `public_url`'s host,
    /// for a domain cutover where both the old and new hostnames must keep
    /// working. `PIDGE_MCP_ALT_HOSTS`, comma-separated `host` or `host:port`,
    /// default empty.
    pub alt_hosts: Vec<String>,
    /// Origins whose previously issued access tokens must keep verifying
    /// after `public_url` (the issuer) changes. `PIDGE_MCP_LEGACY_ISSUERS`,
    /// comma-separated absolute `http`/`https` origins with no trailing
    /// slash, default empty. New access tokens are always issued under the
    /// current issuer only.
    pub legacy_issuers: Vec<String>,
    /// The tracing subscriber's output format. `PIDGE_MCP_LOG_FORMAT`,
    /// default `Json`.
    pub log_format: LogFormat,
    /// Extra hosts an OAuth client may register as its redirect target
    /// (over https), besides [`DEFAULT_REDIRECT_HOSTS`] and loopback
    /// (`localhost`, `127.0.0.1`, `[::1]`, any port, http or https).
    /// `PIDGE_MCP_REDIRECT_HOSTS`, comma-separated host names matched
    /// exactly (no scheme, port, path or wildcard), default empty.
    pub redirect_hosts: Vec<String>,
    /// Where the engine keeps each user's index and preferences, and the
    /// Google OAuth client for Gmail mailboxes.
    pub engine: EngineConfig,
    /// The server's own AI, for every user without a key of their own: an
    /// Ailloy config (YAML) whose `defaults.eval` (and `fallbacks.eval`)
    /// answer eval and whose `defaults.chat`, when set, may be used for
    /// what needs a language model. `PIDGE_MCP_AI_CONFIG`, default none.
    /// Keys in it come from the environment (`auth: { env: ... }`) or the
    /// managed identity, never inline.
    pub ai: Option<ailloy::config::Config>,
}

/// Where a user's preferences (categories, rules, policy: small JSON) live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefsBackend {
    /// An Azure Blob container, authenticated with the ambient Azure
    /// identity. `PIDGE_MCP_PREFS_URL`, e.g. `https://<account>.blob.core.windows.net/prefs`.
    Blob(Url),
    /// One file per user under a directory (development).
    /// `PIDGE_MCP_PREFS_DIR`.
    Dir(PathBuf),
}

/// Where the activity log (each request's intent and its tool calls) goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityBackend {
    /// An Azure Blob container of append blobs, one per user per day,
    /// authenticated with the ambient Azure identity.
    /// `PIDGE_MCP_ACTIVITY_URL`, e.g. `https://<account>.blob.core.windows.net/activity`.
    Blob(Url),
    /// One folder per user under a directory (development); default
    /// `<temp>/pidge-activity`.
    Dir(PathBuf),
}

/// The engine's storage and the Google client.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Per-user index files (a cache, rebuilt from the mailboxes when lost).
    /// `PIDGE_MCP_INDEX_DIR`, default `<temp>/pidge-index`.
    pub index_dir: PathBuf,
    pub prefs: PrefsBackend,
    pub activity: ActivityBackend,
    /// What has been read from each user's receipts: a blob per user
    /// (`PIDGE_MCP_RECEIPTS_URL`, e.g.
    /// `https://<account>.blob.core.windows.net/receipts`), or files
    /// (development; default `<temp>/pidge-receipts`).
    pub receipts: PrefsBackend,
    /// A Google Cloud "Web application" OAuth client whose redirect URI is
    /// `<public url>/callback/google`. `PIDGE_GOOGLE_CLIENT_ID` and
    /// `PIDGE_GOOGLE_CLIENT_SECRET`; Gmail mailboxes cannot be connected
    /// without them.
    pub google: Option<(String, String)>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        let tmp = std::env::temp_dir();
        Self {
            index_dir: tmp.join("pidge-index"),
            prefs: PrefsBackend::Dir(tmp.join("pidge-prefs")),
            activity: ActivityBackend::Dir(tmp.join("pidge-activity")),
            receipts: PrefsBackend::Dir(tmp.join("pidge-receipts")),
            google: None,
        }
    }
}

/// The hosts OAuth clients may redirect to over https with no
/// configuration: Claude, ChatGPT and Microsoft 365 Copilot (declarative
/// agents redirect to Teams, Copilot Studio to its connector consent host).
/// `PIDGE_MCP_REDIRECT_HOSTS` adds more.
pub const DEFAULT_REDIRECT_HOSTS: &[&str] = &[
    "claude.ai",
    "claude.com",
    "chatgpt.com",
    "teams.microsoft.com",
    "global.consent.azure-apim.net",
];

/// `PIDGE_MCP_MARKITDOWN`, default `markitdown` (looked up on `PATH`).
/// Separate from [`Config::from_env`] so `--convert-check` needs no other
/// configuration.
pub fn markitdown_from_env() -> PathBuf {
    std::env::var_os("PIDGE_MCP_MARKITDOWN")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("markitdown"), PathBuf::from)
}

/// `PIDGE_MCP_PDFTOTEXT`, default `pdftotext` (looked up on `PATH`).
pub fn pdftotext_from_env() -> PathBuf {
    std::env::var_os("PIDGE_MCP_PDFTOTEXT")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("pdftotext"), PathBuf::from)
}

/// `PIDGE_MCP_PYTHON`, default `python3`; for `--pdf-check` too.
pub fn python_from_env() -> PathBuf {
    std::env::var_os("PIDGE_MCP_PYTHON")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("python3"), PathBuf::from)
}

/// `PIDGE_MCP_AI_CONFIG`: an Ailloy config with an eval node, and no key
/// written into it.
fn parse_ai_config(yaml: &str) -> Result<ailloy::config::Config> {
    let config: ailloy::config::Config =
        serde_norway::from_str(yaml).context("PIDGE_MCP_AI_CONFIG is not a valid Ailloy config")?;
    config
        .default_eval_node()
        .context("PIDGE_MCP_AI_CONFIG needs defaults.eval")?;
    if config
        .nodes
        .values()
        .any(|n| matches!(n.auth, Some(ailloy::config::Auth::ApiKey(_))))
    {
        bail!(
            "PIDGE_MCP_AI_CONFIG must not hold keys: use auth: {{ env: ... }} or managed_identity"
        );
    }
    Ok(config)
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let vars: HashMap<String, String> = std::env::vars().collect();
        Self::from_map(&vars)
    }

    /// All the parsing `from_env` does, over an explicit map instead of the
    /// process environment, so tests can exercise it without `set_var`.
    pub fn from_map(vars: &HashMap<String, String>) -> Result<Self> {
        let port = match vars.get("PORT") {
            Some(v) => v.parse().context("PORT must be a number")?,
            None => 8080,
        };

        let public_url = vars.get("PIDGE_MCP_PUBLIC_URL").context(
            "PIDGE_MCP_PUBLIC_URL is required (e.g. https://host or http://localhost:8080)",
        )?;
        let public_url: Url = public_url
            .trim_end_matches('/')
            .parse()
            .context("PIDGE_MCP_PUBLIC_URL must be an absolute URL")?;
        if public_url.scheme() != "https" && public_url.host_str() != Some("localhost") {
            bail!("PIDGE_MCP_PUBLIC_URL must use https (http is only allowed for localhost)");
        }

        let allowed_emails: HashSet<String> = vars
            .get("PIDGE_MCP_ALLOWED_EMAILS")
            .context("PIDGE_MCP_ALLOWED_EMAILS is required (comma-separated)")?
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if allowed_emails.is_empty() {
            bail!("PIDGE_MCP_ALLOWED_EMAILS must list at least one address");
        }

        let secrets = match (
            vars.get("PIDGE_MCP_KEYVAULT_URL"),
            vars.get("PIDGE_MCP_SECRETS_DIR"),
        ) {
            (Some(vault), None) => SecretsBackend::KeyVault {
                vault_url: vault
                    .parse()
                    .context("PIDGE_MCP_KEYVAULT_URL must be a URL")?,
            },
            (None, Some(dir)) => SecretsBackend::File { dir: dir.into() },
            (Some(_), Some(_)) => {
                bail!("set only one of PIDGE_MCP_KEYVAULT_URL and PIDGE_MCP_SECRETS_DIR")
            }
            (None, None) => {
                bail!("set PIDGE_MCP_KEYVAULT_URL (Azure) or PIDGE_MCP_SECRETS_DIR (dev)")
            }
        };

        let markitdown = vars
            .get("PIDGE_MCP_MARKITDOWN")
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from("markitdown"), PathBuf::from);

        let alt_hosts: Vec<String> = vars
            .get("PIDGE_MCP_ALT_HOSTS")
            .map(|v| {
                v.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let legacy_issuers: Vec<String> = vars
            .get("PIDGE_MCP_LEGACY_ISSUERS")
            .map(|v| {
                v.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.trim_end_matches('/').to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for issuer in &legacy_issuers {
            let parsed: Url = issuer.parse().with_context(|| {
                format!("PIDGE_MCP_LEGACY_ISSUERS: {issuer:?} is not an absolute URL")
            })?;
            if parsed.scheme() != "http" && parsed.scheme() != "https" {
                bail!("PIDGE_MCP_LEGACY_ISSUERS: {issuer:?} must be an http or https URL");
            }
        }

        let log_format = parse_log_format(vars.get("PIDGE_MCP_LOG_FORMAT").map(String::as_str))?;

        let redirect_hosts: Vec<String> = vars
            .get("PIDGE_MCP_REDIRECT_HOSTS")
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if let Some(bad) = redirect_hosts
            .iter()
            .find(|h| h.contains(|c: char| matches!(c, '/' | ':' | '@' | '*') || c.is_whitespace()))
        {
            bail!(
                "PIDGE_MCP_REDIRECT_HOSTS: {bad:?} must be a bare host name (no scheme, port, path or wildcard)"
            );
        }

        let mut engine = EngineConfig::default();
        if let Some(dir) = vars.get("PIDGE_MCP_INDEX_DIR").filter(|v| !v.is_empty()) {
            engine.index_dir = PathBuf::from(dir);
        }
        match (
            vars.get("PIDGE_MCP_PREFS_URL"),
            vars.get("PIDGE_MCP_PREFS_DIR"),
        ) {
            (Some(url), None) => {
                let url: Url = url
                    .trim_end_matches('/')
                    .parse()
                    .context("PIDGE_MCP_PREFS_URL must be an absolute URL")?;
                if url.scheme() != "https" {
                    bail!("PIDGE_MCP_PREFS_URL must use https");
                }
                engine.prefs = PrefsBackend::Blob(url);
            }
            (None, Some(dir)) => engine.prefs = PrefsBackend::Dir(PathBuf::from(dir)),
            (Some(_), Some(_)) => {
                bail!("set only one of PIDGE_MCP_PREFS_URL and PIDGE_MCP_PREFS_DIR")
            }
            (None, None) => {
                if let SecretsBackend::File { dir } = &secrets {
                    engine.prefs = PrefsBackend::Dir(dir.join("prefs"));
                }
            }
        }
        if let Some(url) = vars.get("PIDGE_MCP_ACTIVITY_URL").filter(|v| !v.is_empty()) {
            let url: Url = url
                .trim_end_matches('/')
                .parse()
                .context("PIDGE_MCP_ACTIVITY_URL must be an absolute URL")?;
            if url.scheme() != "https" {
                bail!("PIDGE_MCP_ACTIVITY_URL must use https");
            }
            engine.activity = ActivityBackend::Blob(url);
        }
        if let Some(url) = vars.get("PIDGE_MCP_RECEIPTS_URL").filter(|v| !v.is_empty()) {
            let url: Url = url
                .trim_end_matches('/')
                .parse()
                .context("PIDGE_MCP_RECEIPTS_URL must be an absolute URL")?;
            if url.scheme() != "https" {
                bail!("PIDGE_MCP_RECEIPTS_URL must use https");
            }
            engine.receipts = PrefsBackend::Blob(url);
        }
        engine.google = match (
            vars.get("PIDGE_GOOGLE_CLIENT_ID").filter(|v| !v.is_empty()),
            vars.get("PIDGE_GOOGLE_CLIENT_SECRET")
                .filter(|v| !v.is_empty()),
        ) {
            (Some(id), Some(secret)) => Some((id.clone(), secret.clone())),
            (None, None) => None,
            _ => {
                bail!("set both PIDGE_GOOGLE_CLIENT_ID and PIDGE_GOOGLE_CLIENT_SECRET, or neither")
            }
        };
        let ai = match vars
            .get("PIDGE_MCP_AI_CONFIG")
            .filter(|v| !v.trim().is_empty())
        {
            Some(yaml) => Some(parse_ai_config(yaml)?),
            None => None,
        };
        Ok(Self {
            ai,
            engine,
            markitdown,
            pdftotext: vars
                .get("PIDGE_MCP_PDFTOTEXT")
                .filter(|v| !v.is_empty())
                .map_or_else(|| PathBuf::from("pdftotext"), PathBuf::from),
            python: vars
                .get("PIDGE_MCP_PYTHON")
                .filter(|v| !v.is_empty())
                .map_or_else(|| PathBuf::from("python3"), PathBuf::from),
            port,
            public_url,
            allowed_emails,
            secrets,
            alt_hosts,
            legacy_issuers,
            log_format,
            redirect_hosts,
        })
    }

    /// The public origin without a trailing slash, for building URLs.
    pub fn base_url(&self) -> &str {
        self.public_url.as_str().trim_end_matches('/')
    }

    /// The OAuth protected resource identifier: the MCP endpoint URL.
    pub fn resource_url(&self) -> String {
        format!("{}/mcp", self.base_url())
    }

    /// Whether a client's RFC 8707 `resource` names this server: the
    /// current [`Self::resource_url`], or `<legacy issuer>/mcp` for any of
    /// [`Self::legacy_issuers`], so a client configured before a domain
    /// cutover can still authorize and refresh. A trailing slash is
    /// ignored. Tokens are always minted for the current resource.
    pub fn accepts_resource(&self, resource: &str) -> bool {
        let resource = resource.trim_end_matches('/');
        resource == self.resource_url()
            || self
                .legacy_issuers
                .iter()
                .any(|issuer| resource == format!("{issuer}/mcp"))
    }

    /// Where Microsoft sends the user back after sign-in.
    pub fn microsoft_callback_url(&self) -> String {
        format!("{}/callback", self.base_url())
    }

    /// The redirect URI registered on the Google OAuth client.
    pub fn google_callback_url(&self) -> String {
        format!("{}/callback/google", self.base_url())
    }

    pub fn is_allowed(&self, email: &str) -> bool {
        self.allowed_emails.contains(&email.to_ascii_lowercase())
    }

    /// Whether an OAuth client may be sent to `uri` after sign-in: https to
    /// one of [`DEFAULT_REDIRECT_HOSTS`] or [`Self::redirect_hosts`] (exact
    /// host match), or http/https to loopback on any port, never with a
    /// fragment. Checked at `/register` and again at `/authorize`, so a
    /// client registered before the allowlist existed can't start a sign-in
    /// towards another host.
    pub fn redirect_uri_allowed(&self, uri: &str) -> bool {
        let Ok(url) = Url::parse(uri) else {
            return false;
        };
        if url.fragment().is_some() {
            return false;
        }
        let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
            return false;
        };
        let loopback = matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]");
        match url.scheme() {
            "http" => loopback,
            "https" => {
                loopback
                    || DEFAULT_REDIRECT_HOSTS.contains(&host.as_str())
                    || self.redirect_hosts.contains(&host)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_ai_config_is_read_and_holds_no_keys() {
        let ok = "nodes:\n  microsoft-foundry/Decision-1.1:\n    provider: microsoft-foundry\n    model: Decision-1.1\n    endpoint: https://example.services.ai.azure.com\n    auth: { managed_identity: true }\n    capabilities: [eval]\n  typesafe/jev-latest:\n    provider: typesafe\n    model: jev-latest\n    auth: { env: TYPESAFE_API_KEY }\n    capabilities: [eval]\ndefaults:\n  eval: microsoft-foundry/Decision-1.1\nfallbacks:\n  eval: [typesafe/jev-latest]\n";
        let mut vars = base_map();
        vars.insert("PIDGE_MCP_AI_CONFIG".into(), ok.into());
        let c = Config::from_map(&vars).unwrap();
        let ai = c.ai.unwrap();
        let fallbacks: Vec<&str> = ai
            .fallback_nodes_for("eval")
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(fallbacks, ["typesafe/jev-latest"]);

        let no_eval = ok.replace("defaults:\n  eval: microsoft-foundry/Decision-1.1\n", "");
        vars.insert("PIDGE_MCP_AI_CONFIG".into(), no_eval);
        assert!(Config::from_map(&vars).is_err());

        let inline = ok.replace("{ env: TYPESAFE_API_KEY }", "{ api_key: ts-secret }");
        vars.insert("PIDGE_MCP_AI_CONFIG".into(), inline);
        let e = Config::from_map(&vars).unwrap_err().to_string();
        assert!(
            e.contains("must not hold keys") && !e.contains("ts-secret"),
            "{e}"
        );

        vars.remove("PIDGE_MCP_AI_CONFIG");
        assert!(Config::from_map(&vars).unwrap().ai.is_none());
    }

    fn base_map() -> HashMap<String, String> {
        HashMap::from([
            (
                "PIDGE_MCP_PUBLIC_URL".to_string(),
                "http://localhost:8080".to_string(),
            ),
            (
                "PIDGE_MCP_ALLOWED_EMAILS".to_string(),
                "jane@example.com".to_string(),
            ),
            (
                "PIDGE_MCP_SECRETS_DIR".to_string(),
                "/tmp/pidge-mcp-secrets".to_string(),
            ),
        ])
    }

    #[test]
    fn from_map_parses_alt_hosts_and_legacy_issuers() {
        let mut vars = base_map();
        vars.insert(
            "PIDGE_MCP_ALT_HOSTS".to_string(),
            "ca-x.example.io, pidge.mklab.se:443".to_string(),
        );
        vars.insert(
            "PIDGE_MCP_LEGACY_ISSUERS".to_string(),
            "https://old.test/".to_string(),
        );

        let config = Config::from_map(&vars).unwrap();
        assert_eq!(
            config.alt_hosts,
            vec![
                "ca-x.example.io".to_string(),
                "pidge.mklab.se:443".to_string()
            ]
        );
        assert_eq!(config.legacy_issuers, vec!["https://old.test".to_string()]);
    }

    #[test]
    fn accepts_the_current_resource_and_legacy_issuers_resources_only() {
        let mut vars = base_map();
        vars.insert(
            "PIDGE_MCP_LEGACY_ISSUERS".to_string(),
            "https://old.test".to_string(),
        );
        let config = Config::from_map(&vars).unwrap();
        assert!(config.accepts_resource("http://localhost:8080/mcp"));
        assert!(config.accepts_resource("http://localhost:8080/mcp/"));
        assert!(config.accepts_resource("https://old.test/mcp"));
        assert!(!config.accepts_resource("https://old.test"));
        assert!(!config.accepts_resource("https://old.test/mcp/extra"));
        assert!(!config.accepts_resource("https://evil.test/mcp"));

        let config = Config::from_map(&base_map()).unwrap();
        assert!(!config.accepts_resource("https://old.test/mcp"));
    }

    #[test]
    fn from_map_defaults_alt_hosts_and_legacy_issuers_to_empty() {
        let config = Config::from_map(&base_map()).unwrap();
        assert!(config.alt_hosts.is_empty());
        assert!(config.legacy_issuers.is_empty());
    }

    #[test]
    fn from_map_rejects_a_legacy_issuer_that_is_not_an_absolute_url() {
        let mut vars = base_map();
        vars.insert(
            "PIDGE_MCP_LEGACY_ISSUERS".to_string(),
            "not-a-url".to_string(),
        );
        let err = Config::from_map(&vars).unwrap_err();
        assert!(
            err.to_string().contains("not-a-url"),
            "error should name the bad value: {err}"
        );
    }

    #[test]
    fn from_map_defaults_log_format_to_json_and_accepts_text() {
        let config = Config::from_map(&base_map()).unwrap();
        assert_eq!(config.log_format, LogFormat::Json);

        let mut vars = base_map();
        vars.insert("PIDGE_MCP_LOG_FORMAT".to_string(), "text".to_string());
        let config = Config::from_map(&vars).unwrap();
        assert_eq!(config.log_format, LogFormat::Text);

        let mut vars = base_map();
        vars.insert("PIDGE_MCP_LOG_FORMAT".to_string(), "json".to_string());
        let config = Config::from_map(&vars).unwrap();
        assert_eq!(config.log_format, LogFormat::Json);
    }

    #[test]
    fn redirect_uris_are_limited_to_the_allowlisted_hosts_and_loopback() {
        let config = Config::from_map(&base_map()).unwrap();
        assert!(config.redirect_hosts.is_empty());
        for ok in [
            "https://claude.ai/api/mcp/auth_callback",
            "https://chatgpt.com/connector_platform_oauth_redirect",
            "https://teams.microsoft.com/api/platform/v1.0/oAuthRedirect",
            "https://global.consent.azure-apim.net/redirect/example-connector",
            "https://CLAUDE.AI/cb",
            "http://localhost:6274/oauth/callback",
            "http://127.0.0.1:8123/cb",
            "http://[::1]:9000/cb",
            "https://localhost/cb",
        ] {
            assert!(config.redirect_uri_allowed(ok), "{ok}");
        }
        for bad in [
            "https://evil.example/cb",
            "https://claude.ai.evil.example/cb",
            "https://evil.claude.ai/cb",
            "http://claude.ai/cb",
            "http://evil.example/cb",
            "https://claude.ai/cb#frag",
            "myapp://callback",
            "not a url",
        ] {
            assert!(!config.redirect_uri_allowed(bad), "{bad}");
        }

        let mut vars = base_map();
        vars.insert(
            "PIDGE_MCP_REDIRECT_HOSTS".to_string(),
            " Inspector.Example.com ,, other.test".to_string(),
        );
        let config = Config::from_map(&vars).unwrap();
        assert_eq!(
            config.redirect_hosts,
            vec![
                "inspector.example.com".to_string(),
                "other.test".to_string()
            ]
        );
        assert!(config.redirect_uri_allowed("https://inspector.example.com/cb"));
        assert!(!config.redirect_uri_allowed("http://inspector.example.com/cb"));
        assert!(!config.redirect_uri_allowed("https://x.inspector.example.com/cb"));

        for bad in ["https://x.test", "x.test:443", "*.x.test", "x.test/cb"] {
            let mut vars = base_map();
            vars.insert("PIDGE_MCP_REDIRECT_HOSTS".to_string(), bad.to_string());
            let err = Config::from_map(&vars).unwrap_err();
            assert!(err.to_string().contains(bad), "{err}");
        }
    }

    #[test]
    fn from_map_rejects_an_unknown_log_format_and_names_it() {
        let mut vars = base_map();
        vars.insert("PIDGE_MCP_LOG_FORMAT".to_string(), "yaml".to_string());
        let err = Config::from_map(&vars).unwrap_err();
        assert!(
            err.to_string().contains("yaml"),
            "error should name the bad value: {err}"
        );
    }

    #[test]
    fn readings_go_to_the_named_container_over_https_only() {
        let mut vars = base_map();
        vars.insert(
            "PIDGE_MCP_RECEIPTS_URL".to_string(),
            "https://acct.blob.core.windows.net/receipts/".to_string(),
        );
        let cfg = Config::from_map(&vars).unwrap();
        assert_eq!(
            cfg.engine.receipts,
            PrefsBackend::Blob(
                "https://acct.blob.core.windows.net/receipts"
                    .parse()
                    .unwrap()
            )
        );

        vars.insert(
            "PIDGE_MCP_RECEIPTS_URL".to_string(),
            "http://acct.blob.core.windows.net/receipts".to_string(),
        );
        let err = Config::from_map(&vars).unwrap_err();
        assert!(err.to_string().contains("PIDGE_MCP_RECEIPTS_URL"), "{err}");
    }

    #[test]
    fn activity_goes_to_the_named_container_over_https_only() {
        let mut vars = base_map();
        vars.insert(
            "PIDGE_MCP_ACTIVITY_URL".to_string(),
            "https://acct.blob.core.windows.net/activity/".to_string(),
        );
        let cfg = Config::from_map(&vars).unwrap();
        assert_eq!(
            cfg.engine.activity,
            ActivityBackend::Blob(
                "https://acct.blob.core.windows.net/activity"
                    .parse()
                    .unwrap()
            )
        );

        vars.insert(
            "PIDGE_MCP_ACTIVITY_URL".to_string(),
            "http://acct.blob.core.windows.net/activity".to_string(),
        );
        let err = Config::from_map(&vars).unwrap_err();
        assert!(err.to_string().contains("PIDGE_MCP_ACTIVITY_URL"), "{err}");
    }
}
