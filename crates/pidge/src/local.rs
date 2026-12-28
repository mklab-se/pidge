//! The local frontend's side of the engine: mailboxes from `config.yaml`
//! (tokens in the keychain or files), the index in the cache dir,
//! preferences next to `config.yaml`, attachments into Downloads, and the
//! detached outbox runner.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use pidge_client::auth::{AuthClient, LocalBackend, TokenStore};
use pidge_client::{GraphClient, GraphProvider};
use pidge_core::provider::{Provider, ProviderKind};
use pidge_core::{Config, Picture};
use pidge_engine::ctx::{Delivered, FileRef};
use pidge_engine::mail_pdf::{Page, RENDERED};
use pidge_engine::receipts::AiReader;
use pidge_engine::{
    AccountInfo, FilePrefs, FileReadings, Frontend, Host, OpError, OpResult, Prefs, PrefsStore,
    User,
};
use pidge_store::Store;

pub struct LocalHost {
    frontend: Frontend,
    graph: Arc<GraphClient>,
}

fn config_path(name: &str) -> Result<PathBuf> {
    Ok(pidge_core::paths::config_dir()
        .context("no config directory on this platform")?
        .join(name))
}

fn cache_path(name: &str) -> Result<PathBuf> {
    Ok(pidge_core::paths::cache_dir()
        .context("no cache directory on this platform")?
        .join(name))
}

/// Providers for every mailbox in `config.yaml`.
fn providers(config: &Config, graph: &Arc<GraphClient>) -> Vec<Arc<dyn Provider>> {
    let google = crate::commands::account_add::google_client(config);
    let http = reqwest::Client::builder()
        .user_agent(format!("pidge/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_default();
    let mut out: Vec<Arc<dyn Provider>> = Vec::new();
    for a in &config.accounts {
        match a.provider {
            ProviderKind::Microsoft => {
                out.push(Arc::new(GraphProvider::new(graph.clone(), a.email.clone())));
            }
            ProviderKind::Google => match &google {
                Some(cfg) => {
                    let auth = pidge_gmail::GoogleAuth::new(
                        http.clone(),
                        cfg.clone(),
                        Arc::new(LocalBackend),
                        a.email.clone(),
                    );
                    out.push(Arc::new(pidge_gmail::GmailProvider::new(auth)));
                }
                None => tracing::warn!(
                    account = %a.email,
                    "skipping a Gmail mailbox: no Google OAuth client configured (docs/gmail.md)"
                ),
            },
        }
    }
    out
}

/// The local user, ready to run operations.
pub async fn open_user(frontend: Frontend) -> Result<Arc<User>> {
    let config = Config::load()?;
    let auth = AuthClient::from_env().context("could not set up Microsoft sign-in")?;
    let graph = Arc::new(GraphClient::new(auth)?);
    let store = Arc::new(Store::open(&cache_path("index.db")?)?);
    let prefs = Arc::new(FilePrefs::new(config_path("prefs.json")?));
    seed_prefs(prefs.as_ref(), &config).await;
    let user = User::new(
        "local",
        store,
        prefs,
        providers(&config, &graph),
        Arc::new(LocalHost { frontend, graph }),
    );
    // `PIDGE_NO_AI=1`: rules and signals only, nothing spent on a model.
    if std::env::var_os("PIDGE_NO_AI").is_none()
        && let Some(ai) = crate::commands::ai::client()
    {
        user.set_ai(Some(Arc::new(ai)));
    }
    if std::env::var_os("PIDGE_NO_AI").is_none()
        && let Some(chat) = crate::commands::ai::chat_client()
    {
        user.set_reader(Some(Arc::new(AiReader(Arc::new(chat)))));
    }
    user.set_readings(Arc::new(FileReadings::new(config_path("receipts.json")?)));
    user.prepare().await;
    Ok(user)
}

/// The first time: carry over the default account and trusted senders.
async fn seed_prefs(store: &FilePrefs, config: &Config) {
    if let Ok(None) = store.load().await {
        let p = Prefs {
            default_sender: config.defaults.send.clone(),
            vips: config.trusted_senders.clone(),
            ..Default::default()
        };
        let _ = store.save(&p).await;
    }
}

fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_string();
    if cleaned.is_empty() {
        "attachment".into()
    } else {
        cleaned.chars().take(150).collect()
    }
}

#[async_trait]
impl Host for LocalHost {
    fn frontend(&self) -> Frontend {
        self.frontend
    }

    fn default_timezone(&self) -> String {
        iana_time_zone::get_timezone().unwrap_or_else(|_| "Europe/Stockholm".into())
    }

    async fn accounts(&self) -> Vec<AccountInfo> {
        let config = Config::load().unwrap_or_default();
        let mut out = Vec::new();
        for a in &config.accounts {
            let status = match TokenStore::load(&a.email, a.storage) {
                Ok(Some(_)) => "ok",
                _ => "needs sign-in (pidge account add)",
            };
            out.push(AccountInfo {
                address: a.email.clone(),
                provider: a.provider,
                status: status.into(),
            });
        }
        out
    }

    async fn connect(&self, provider: ProviderKind, _email: Option<&str>) -> OpResult<String> {
        let email = crate::commands::account_add::sign_in(provider, Default::default(), |url| {
            eprintln!("Sign in at: {url}");
            let _ = crate::commands::account_add::open_browser(url);
        })
        .await
        .map_err(|e| OpError::new(pidge_engine::ErrorKind::Provider, e.to_string()))?;
        Ok(format!(
            "Signed in as {email}. It is used from the next request (restart the MCP server if it does not show)."
        ))
    }

    async fn disconnect(&self, address: &str) -> OpResult<String> {
        let mut config = Config::load().map_err(|e| OpError::internal(e.to_string()))?;
        let storage = config.find(address).map(|a| a.storage).unwrap_or_default();
        let _ = TokenStore::delete(address, storage);
        config.remove_account(address);
        config
            .save()
            .map_err(|e| OpError::internal(e.to_string()))?;
        Ok(format!("Signed out of {address}."))
    }

    async fn ai_setup(&self) -> OpResult<String> {
        Ok("The user runs `pidge ai config` in a terminal to set up their own AI key (a decision model through Ailloy: TypeSafe Jev or Microsoft-Decision), then `pidge ai enable`.".into())
    }

    async fn deliver(&self, file: &FileRef, bytes: Vec<u8>) -> OpResult<Delivered> {
        let dir = dirs::download_dir()
            .or_else(dirs::home_dir)
            .ok_or_else(|| OpError::internal("no Downloads folder"))?;
        let name = safe_file_name(&file.name);
        let mut path = dir.join(&name);
        let mut n = 1;
        while path.exists() {
            let (stem, ext) = match name.rsplit_once('.') {
                Some((s, e)) => (s.to_string(), format!(".{e}")),
                None => (name.clone(), String::new()),
            };
            path = dir.join(format!("{stem} ({n}){ext}"));
            n += 1;
        }
        tokio::fs::write(&path, bytes)
            .await
            .map_err(|e| OpError::internal(e.to_string()))?;
        Ok(Delivered {
            text: format!("Saved to {}", path.display()),
            url: None,
        })
    }

    async fn fetch_pictures(&self, urls: &[String]) -> Vec<Option<Picture>> {
        pidge_client::public::pictures(urls).await
    }

    /// With WeasyPrint, when it is installed and works.
    async fn render_pdf(&self, page: &Page) -> Option<Result<Vec<u8>, String>> {
        let python = python_of(&which("weasyprint")?)?;
        let dir = work_dir("pdf");
        let rendered = render_in(&python, page, &dir).await;
        let _ = tokio::fs::remove_dir_all(&dir).await;
        match rendered {
            Ok(pdf) => Some(Ok(pdf)),
            Err(e) => {
                tracing::warn!(error = %e, "WeasyPrint is installed but made no PDF");
                None
            }
        }
    }

    /// `pdftotext` for a PDF (at once) and `markitdown` for the rest (and
    /// for a PDF it finds no text in), whichever is installed.
    async fn convert_document(
        &self,
        name: &str,
        _content_type: &str,
        bytes: Vec<u8>,
    ) -> Option<Result<String, String>> {
        let pdf = bytes.starts_with(b"%PDF-") || name.to_ascii_lowercase().ends_with(".pdf");
        let pdftotext = if pdf { which("pdftotext") } else { None };
        let markitdown = which("markitdown");
        if pdftotext.is_none() && markitdown.is_none() {
            return None;
        }
        let dir = work_dir("convert");
        let _ = tokio::fs::create_dir_all(&dir).await;
        let path = dir.join(safe_file_name(name));
        if let Err(e) = tokio::fs::write(&path, bytes).await {
            return Some(Err(e.to_string()));
        }
        if let Some(exe) = pdftotext {
            let run = tokio::process::Command::new(exe)
                .args(["-layout", "-enc", "UTF-8", "-q"])
                .arg(&path)
                .arg("-")
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .output();
            let text = match tokio::time::timeout(Duration::from_secs(15), run).await {
                Ok(Ok(out)) if out.status.success() => {
                    pidge_engine::render::pdf_text(&String::from_utf8_lossy(&out.stdout))
                }
                _ => None,
            };
            if text.is_some() || markitdown.is_none() {
                let _ = tokio::fs::remove_dir_all(&dir).await;
                return Some(text.ok_or_else(|| "no text found in the PDF".to_string()));
            }
        }
        let Some(exe) = markitdown else {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            return None;
        };
        let run = tokio::process::Command::new(exe)
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let result = match tokio::time::timeout(Duration::from_secs(30), run).await {
            Ok(Ok(out)) if out.status.success() => {
                Ok(String::from_utf8_lossy(&out.stdout).to_string())
            }
            Ok(Ok(_)) => Err("markitdown could not read it".into()),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("conversion took too long".into()),
        };
        let _ = tokio::fs::remove_dir_all(&dir).await;
        Some(result)
    }

    async fn record(&self, line: String) {
        let Some(dir) = pidge_core::paths::cache_dir().map(|d| d.join("activity")) else {
            return;
        };
        if let Err(e) = pidge_engine::activity::append_line(&dir, Utc::now(), &line) {
            tracing::warn!(error = %e, "could not keep an activity line");
        }
    }

    async fn one_click_unsubscribe(&self, url: &str) -> Result<(), String> {
        self.graph
            .unsubscribe_one_click(url)
            .await
            .map_err(|e| e.to_string())
    }

    /// A process that ends cannot hold a send: start a detached runner.
    fn outbox_due(&self, _at: DateTime<Utc>) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["outbox", "run"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        }
        if let Err(e) = cmd.spawn() {
            tracing::warn!(error = %e, "could not start the outbox runner; held mail goes out on the next pidge command");
        }
    }
}

/// A folder of its own for one piece of work.
fn work_dir(what: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("pidge-{what}-{}-{n}", std::process::id()))
}

/// The Python a script runs with, from its first line: the one WeasyPrint is
/// installed in, wherever that is.
fn python_of(script: &Path) -> Option<PathBuf> {
    let start = std::fs::read(script).ok()?;
    let line = start.strip_prefix(b"#!")?.split(|b| *b == b'\n').next()?;
    let exe = std::str::from_utf8(line).ok()?.trim();
    (exe.contains("python") && !exe.contains(' ')).then(|| PathBuf::from(exe))
}

async fn render_in(python: &Path, page: &Page, dir: &Path) -> Result<Vec<u8>> {
    tokio::fs::create_dir_all(dir).await?;
    let script = page.write_to(dir)?;
    let mut child = tokio::process::Command::new(python)
        .arg("-I")
        .arg(script)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let status = tokio::time::timeout(Duration::from_secs(60), child.wait()).await??;
    anyhow::ensure!(status.success(), "{status}");
    let pdf = tokio::fs::read(dir.join(RENDERED)).await?;
    anyhow::ensure!(pdf.starts_with(b"%PDF-"), "not a PDF");
    Ok(pdf)
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
        let exe = dir.join(format!("{name}.exe"));
        exe.is_file().then_some(exe)
    })
}

/// `pidge mcp serve`: the engine's tools over stdio.
pub async fn serve_stdio() -> Result<()> {
    use rmcp::ServiceExt;
    let user = open_user(Frontend::Mcp).await?;
    user.record(pidge_engine::activity::start_line()).await;
    let server = pidge_engine::mcp::PidgeServer::new(Local(user.clone()));
    let running = server
        .serve(rmcp::transport::stdio())
        .await
        .context("could not start the MCP server on stdio")?;
    let ended = running.waiting().await;
    // The client is gone; what it was promised is done all the same.
    let _ = tokio::time::timeout(Duration::from_secs(20), user.finish()).await;
    ended?;
    Ok(())
}

struct Local(Arc<User>);

#[async_trait]
impl pidge_engine::mcp::UserSource for Local {
    async fn user(
        &self,
        _ctx: &rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<Arc<User>, String> {
        // Pick up mailboxes added since the server started.
        if let Ok(config) = Config::load()
            && config.accounts.len() != self.0.providers().len()
            && let Ok(auth) = AuthClient::from_env()
            && let Ok(graph) = GraphClient::new(auth)
        {
            self.0.set_providers(providers(&config, &Arc::new(graph)));
        }
        Ok(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::safe_file_name;
    use chrono::{DateTime, Utc};
    use pidge_engine::activity::append_line;

    #[test]
    fn lines_are_appended_to_the_days_file() {
        let dir = tempfile::tempdir().unwrap();
        let at = DateTime::parse_from_rfc3339("2026-11-22T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let logs = dir.path().join("activity");

        append_line(&logs, at, r#"{"n":1}"#).unwrap();
        append_line(&logs, at, r#"{"n":2}"#).unwrap();

        let text = std::fs::read_to_string(logs.join("2026-11-22.jsonl")).unwrap();
        assert_eq!(text, "{\"n\":1}\n{\"n\":2}\n");
    }

    #[test]
    fn attachment_names_cannot_escape_downloads() {
        assert_eq!(safe_file_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_file_name("..\\x.pdf"), "_x.pdf");
        assert_eq!(safe_file_name(""), "attachment");
        assert_eq!(safe_file_name("Faktura okt.pdf"), "Faktura okt.pdf");
    }
}
