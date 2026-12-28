//! `pidge-mcp`: the remote MCP server for pidge.
//!
//! One binary: an OAuth 2.1 authorization server that delegates sign-in to
//! Microsoft (`oauth`), a bearer-guarded streamable-HTTP MCP endpoint at
//! `/mcp` (the engine's operations, see `engine.rs`), and a secret store for the signing key and per-mailbox
//! refresh tokens (`secrets`). See `deploy/azure/` for hosting.

mod ai;
mod ai_page;
mod app;
mod config;
mod download;
mod engine;
mod logging;
mod mailbox;
mod markitdown;
mod oauth;
mod pdf;
mod secrets;
mod state;
#[cfg(test)]
mod test_support;
mod users;

use std::sync::Arc;

use anyhow::{Context, Result};
use pidge_client::{AuthClient, GraphClient};
use tokio_util::sync::CancellationToken;

use crate::config::{Config, SecretsBackend};
use crate::mailbox::SecretTokenBackend;
use crate::oauth::jwt::Signer;
use crate::secrets::{FileSecrets, KeyVaultSecrets, SIGNING_KEY_SECRET, SharedSecrets};
use crate::state::{AppState, SharedState};

/// Container Apps stops a container 30 s after asking it to.
const FINISH_TIME: std::time::Duration = std::time::Duration::from_secs(22);

#[tokio::main]
async fn main() -> Result<()> {
    // Diagnostics, through the production paths and with no server config:
    // `pidge-mcp --convert-check <file>` converts a document to text,
    // `pidge-mcp --pdf-check <mail.html> <out.pdf>` renders a mail.
    let args: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();
    let checked = match args.iter().map(|a| a.as_path()).collect::<Vec<_>>()[..] {
        [flag, path] if flag.as_os_str() == "--convert-check" => {
            let (markitdown, pdftotext) =
                (config::markitdown_from_env(), config::pdftotext_from_env());
            let with = markitdown::Converters {
                markitdown: &markitdown,
                pdftotext: &pdftotext,
            };
            let chars = markitdown::convert_check(with, path).await;
            Some(chars.map(|n| format!("converted {n} chars")))
        }
        [flag, path, out] if flag.as_os_str() == "--pdf-check" => {
            let python = config::python_from_env();
            let bytes = pdf::check(&python, path, out).await;
            Some(bytes.map(|n| format!("rendered {n} bytes")))
        }
        [] => None,
        _ => Some(Err(
            "usage: pidge-mcp [--convert-check <file> | --pdf-check <mail.html> <out.pdf>]".into(),
        )),
    };
    match checked {
        Some(Ok(done)) => {
            println!("{done}");
            return Ok(());
        }
        Some(Err(e)) => {
            println!("failed: {e}");
            std::process::exit(1);
        }
        None => {}
    }

    // Picked before `Config::from_env` (which may itself fail) so a startup
    // error still logs in the chosen format.
    logging::init(config::log_format_from_env()?);

    forbid_core_dumps_and_ptrace();

    // Conversions a killed process never cleaned up; see `markitdown`.
    let swept = markitdown::sweep_stale_temp_files(std::time::Duration::from_secs(60 * 60));
    if swept > 0 {
        tracing::info!(count = swept, "removed stale attachment temp files");
    }

    let config = Config::from_env()?;
    tracing::info!(
        public_url = %config.public_url,
        allowed = config.allowed_emails.len(),
        log_format = ?config.log_format,
        "starting pidge-mcp {}",
        env!("CARGO_PKG_VERSION")
    );

    let secrets: SharedSecrets = match &config.secrets {
        SecretsBackend::KeyVault { vault_url } => {
            tracing::info!(vault = %vault_url, "secrets: Azure Key Vault");
            Arc::new(KeyVaultSecrets::new(vault_url)?)
        }
        SecretsBackend::File { dir } => {
            tracing::warn!(dir = %dir.display(), "secrets: plaintext files (development only)");
            Arc::new(FileSecrets::new(dir)?)
        }
    };

    let signer = Signer::new(
        &load_or_create_signing_key(&secrets).await?,
        config.base_url(),
        config.resource_url(),
    )?
    .with_legacy_issuers(config.legacy_issuers.clone());

    let token_backend = Arc::new(SecretTokenBackend::new(secrets.clone()));
    let auth = AuthClient::from_env_with_backend(token_backend.clone())?;
    let graph = GraphClient::new(auth)?;

    let state: SharedState = Arc::new(AppState::new(config, signer, graph, token_backend, secrets));

    let cancel = CancellationToken::new();
    let app = app::build_router(state.clone(), cancel.child_token());

    let addr = format!("0.0.0.0:{}", state.config.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .with_context(|| format!("binding {addr}"))?;
    tracing::info!(%addr, "listening");

    let warming = state.clone();
    tokio::spawn(async move { warming.engines.warm(&warming).await });

    let finishing = state.clone();
    let stopped = Arc::new(tokio::sync::Notify::new());
    let stopping = stopped.clone();
    let serving = axum::serve(listener, app).with_graceful_shutdown(async move {
        shutdown_signal().await;
        cancel.cancel();
        stopping.notify_one();
    });
    // An open connection must not keep promised work from being finished.
    tokio::select! {
        ended = serving.into_future() => ended?,
        () = async {
            stopped.notified().await;
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        } => {}
    }
    if tokio::time::timeout(FINISH_TIME, finishing.engines.finish())
        .await
        .is_err()
    {
        tracing::warn!("stopped before everything on its way was done");
    }
    Ok(())
}

/// markitdown runs as our uid, so without this a child exploited by a
/// hostile document could read `/proc/<our pid>/environ` (the managed
/// identity endpoint and secret on Container Apps) or ptrace us. Marking the
/// process non-dumpable makes those files root-only. The child's own
/// environment is scrubbed separately (see `markitdown`).
#[cfg(target_os = "linux")]
fn forbid_core_dumps_and_ptrace() {
    // SAFETY: PR_SET_DUMPABLE takes plain integer arguments and touches no
    // memory of ours.
    let rc = unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) };
    if rc == 0 {
        tracing::info!("process marked non-dumpable");
    } else {
        tracing::info!("could not mark process non-dumpable");
    }
}

#[cfg(not(target_os = "linux"))]
fn forbid_core_dumps_and_ptrace() {}

async fn load_or_create_signing_key(secrets: &SharedSecrets) -> Result<Vec<u8>> {
    if let Some(stored) = secrets.get(SIGNING_KEY_SECRET).await? {
        return Signer::decode_key(&stored);
    }
    tracing::info!("no signing key found; generating one");
    let fresh = Signer::generate_key();
    secrets.set(SIGNING_KEY_SECRET, &fresh).await?;
    Signer::decode_key(&fresh)
}

async fn shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler");
        tokio::select! {
            _ = ctrl_c => {},
            _ = term.recv() => {},
        }
    }
    #[cfg(not(unix))]
    {
        let _ = ctrl_c.await;
    }
    tracing::info!("shutting down");
}
