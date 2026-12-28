//! The bridge to `pidge-engine`: one engine [`User`] per signed-in user,
//! built from their user record and mailbox secrets, kept warm in memory
//! (so background work, held sends and the index survive between calls).
//!
//! Ownership is checked here, once per refresh: a mailbox is handed to the
//! engine only if the user's record lists it *and* the mailbox's own record
//! names the user as owner. The engine never sees anything else, so no
//! operation can reach another user's mailbox.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use pidge_client::GraphProvider;
use pidge_core::Picture;
use pidge_core::provider::{Provider, ProviderKind};
use pidge_engine::ctx::{Delivered, FileRef};
use pidge_engine::mail_pdf::Page;
use pidge_engine::mcp::UserSource;
use pidge_engine::prefs::{Category, Example, Prefs, PrefsStore};
use pidge_engine::receipts::AiReader;
use pidge_engine::{
    AccountInfo, ErrorKind, FilePrefs, FileReadings, Frontend, Host, OpError, OpResult, Readings,
    ReadingsStore, User,
};
use pidge_store::Store;
use rmcp::RoleServer;
use rmcp::service::RequestContext;
use serde_json::Value;

use crate::config::{ActivityBackend, PrefsBackend};
use crate::oauth::bearer::AuthenticatedUser;
use crate::oauth::jwt::random_id;
use crate::state::{AppState, PENDING_TTL, PendingAuthorization, PendingKind, SharedState};
use crate::users::{UserRecord, log_store_error, user_hash, user_hash_long};

/// How long a user's mailbox list is trusted before it is read again.
const REFRESH: Duration = Duration::from_secs(120);

struct Entry {
    user: Arc<User>,
    refreshed: Instant,
}

/// Every signed-in user's engine.
#[derive(Default)]
pub struct Engines {
    users: Mutex<HashMap<String, Entry>>,
    /// One per user: calls that arrive together while a user is being set
    /// up wait for that one setup, so a user never gets two index
    /// connections (which lock each other out of the same file).
    setup: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl Engines {
    /// Re-read the user's mailboxes and AI key on their next call (after a
    /// connect, a disconnect or an AI key change).
    pub fn forget(&self, signin: &str) {
        if let Some(e) = self
            .users
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(&signin.to_ascii_lowercase())
        {
            e.refreshed = Instant::now() - REFRESH * 2;
        }
    }

    /// The kept user for `key`, and whether it is fresh.
    fn existing(&self, key: &str) -> Option<(Arc<User>, bool)> {
        let map = self.users.lock().unwrap_or_else(|p| p.into_inner());
        map.get(key)
            .map(|e| (e.user.clone(), e.refreshed.elapsed() < REFRESH))
    }

    /// Get every known user ready before they call (the server just started):
    /// their index loads in the background.
    pub async fn warm(&self, state: &SharedState) {
        for signin in &state.config.allowed_emails {
            match state.users.load(signin).await {
                Ok(Some(_)) => {
                    if let Err(e) = self.user(state, signin).await {
                        log_store_error("warming up the user", signin, &e);
                    }
                }
                Ok(None) => {}
                Err(e) => log_store_error("loading the user", signin, &e),
            }
        }
    }

    /// Finish what users were promised (the server is stopping).
    pub async fn finish(&self) {
        let users: Vec<Arc<User>> = self
            .users
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .map(|e| e.user.clone())
            .collect();
        futures::future::join_all(users.iter().map(|u| u.finish())).await;
    }

    /// The engine user for `signin`.
    pub async fn user(&self, state: &SharedState, signin: &str) -> Result<Arc<User>> {
        let key = signin.to_ascii_lowercase();
        if let Some((user, true)) = self.existing(&key) {
            return Ok(user);
        }
        let gate = self
            .setup
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(key.clone())
            .or_default()
            .clone();
        let _one_setup = gate.lock().await;
        let existing = self.existing(&key);
        if let Some((user, true)) = existing {
            return Ok(user);
        }
        let record = load_record(state, &key).await?;
        let providers = providers(state, &record).await?;
        let ai = ai_client(state, &key).await;
        let user = match existing {
            Some((user, _)) => {
                user.set_providers(providers);
                user
            }
            None => {
                let cfg = &state.config.engine;
                std::fs::create_dir_all(&cfg.index_dir).ok();
                let store = Arc::new(
                    Store::open(&cfg.index_dir.join(format!("{}.db", user_hash_long(&key))))
                        .context("opening the index")?,
                );
                let prefs: Arc<dyn PrefsStore> = match &cfg.prefs {
                    PrefsBackend::Dir(dir) => Arc::new(FilePrefs::new(
                        dir.join(format!("{}.json", user_hash_long(&key))),
                    )),
                    PrefsBackend::Blob(url) => Arc::new(BlobJson::new(url, &key, "preferences")?),
                };
                let readings: Arc<dyn ReadingsStore> = match &cfg.receipts {
                    PrefsBackend::Dir(dir) => Arc::new(FileReadings::new(
                        dir.join(format!("{}.json", user_hash_long(&key))),
                    )),
                    PrefsBackend::Blob(url) => Arc::new(BlobJson::new(url, &key, "receipts")?),
                };
                seed_prefs(prefs.as_ref(), &record).await;
                let activity = match &cfg.activity {
                    ActivityBackend::Dir(dir) => Activity::Dir(dir.join(user_hash_long(&key))),
                    ActivityBackend::Blob(url) => {
                        Activity::Blob(BlobActivity::new(url.clone(), &key)?)
                    }
                };
                let host = Arc::new(HostedHost {
                    state: Arc::downgrade(state),
                    signin: key.clone(),
                    activity,
                });
                let user = User::new(user_hash(&key), store, prefs, providers, host);
                user.set_readings(readings);
                if let Some(chat) = &state.server_chat {
                    user.set_reader(Some(Arc::new(AiReader(chat.clone()))));
                }
                user.prepare().await;
                user.record(pidge_engine::activity::start_line()).await;
                pidge_engine::sync::keep(&user);
                user
            }
        };
        user.set_ai(ai);
        self.users.lock().unwrap_or_else(|p| p.into_inner()).insert(
            key,
            Entry {
                user: user.clone(),
                refreshed: Instant::now(),
            },
        );
        Ok(user)
    }
}

async fn load_record(state: &AppState, signin: &str) -> Result<UserRecord> {
    match state.users.load(signin).await? {
        Some(r) => Ok(r),
        None => {
            let r = UserRecord::new(signin);
            state.users.save(&r).await?;
            Ok(r)
        }
    }
}

/// The user's mailboxes the engine may use: listed on the record *and*
/// owned by the user per the mailbox's own record.
async fn providers(state: &SharedState, record: &UserRecord) -> Result<Vec<Arc<dyn Provider>>> {
    let mut out: Vec<Arc<dyn Provider>> = Vec::new();
    for mailbox in &record.mailboxes {
        let rec = state.users.load_mailbox(mailbox).await?;
        let provider = match rec {
            Some(r) if !r.owner.eq_ignore_ascii_case(&record.signin) => {
                tracing::warn!(
                    user = %user_hash(&record.signin),
                    mailbox = %user_hash(mailbox),
                    "mailbox left out: its record names another owner"
                );
                continue;
            }
            Some(r) => r.provider,
            // Nothing stored: Microsoft, which then reports it needs a reconnect.
            None => ProviderKind::Microsoft,
        };
        match provider {
            ProviderKind::Microsoft => {
                out.push(Arc::new(GraphProvider::new(
                    state.graph.clone(),
                    mailbox.clone(),
                )));
            }
            ProviderKind::Google => {
                let Some((id, secret)) = &state.config.engine.google else {
                    tracing::warn!(mailbox = %user_hash(mailbox), "Gmail mailbox skipped: no Google client configured");
                    continue;
                };
                let auth = pidge_gmail::GoogleAuth::new(
                    state.http.clone(),
                    pidge_gmail::GoogleOAuthConfig::new(id.clone(), secret.clone()),
                    state.token_backend.clone(),
                    mailbox.clone(),
                );
                out.push(Arc::new(pidge_gmail::GmailProvider::new(auth)));
            }
        }
    }
    Ok(out)
}

/// The user's own key when they set one, else the server's AI.
async fn ai_client(state: &AppState, signin: &str) -> Option<Arc<ailloy::Client>> {
    match crate::ai::load(&state.secrets, signin).await {
        Ok(Some(secret)) => crate::ai::build_client(&secret, state.ai_endpoint.as_deref())
            .ok()
            .map(Arc::new),
        _ => state.server_ai.clone(),
    }
}

/// First use: carry the user's settings and their inbox-review categories
/// over from the user record.
async fn seed_prefs(store: &dyn PrefsStore, record: &UserRecord) {
    match store.load().await {
        Ok(None) => {}
        _ => return,
    }
    let mut p = Prefs {
        timezone: Some(record.timezone.clone()).filter(|t| !t.is_empty()),
        default_sender: Some(record.default_sender.clone()).filter(|s| !s.is_empty()),
        vips: record.trusted_senders.clone(),
        ..Default::default()
    };
    if let Some(cats) = record
        .review
        .as_ref()
        .and_then(|r| r.get("categories"))
        .and_then(Value::as_array)
    {
        let defaults = pidge_engine::prefs::default_categories();
        let converted: Vec<Category> = cats
            .iter()
            .filter_map(|c| {
                let name = c.get("name")?.as_str()?.to_string();
                let base = defaults.iter().find(|d| d.name == name);
                Some(Category {
                    description: c
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    rules: c
                        .get("rules")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default(),
                    examples: c
                        .get("examples")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|e| {
                                    Some(Example {
                                        from: e.get("from")?.as_str()?.to_string(),
                                        subject: e.get("subject")?.as_str()?.to_string(),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    kinds: base.map(|b| b.kinds.clone()).unwrap_or_default(),
                    sweep: c
                        .get("bulk_suggestion")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                        || base.is_some_and(|b| b.sweep),
                    name,
                })
            })
            .collect();
        if !converted.is_empty() {
            p.categories = Some(converted);
            p.categories_confirmed = true;
        }
    }
    let _ = store.save(&p).await;
}

/// A JSON value per user in an Azure Blob container (preferences, receipt
/// readings), written with the server's managed identity.
pub struct BlobJson {
    url: url::Url,
    /// What it holds, for errors.
    what: &'static str,
    credential: Arc<dyn azure_core::credentials::TokenCredential>,
    http: reqwest::Client,
}

impl BlobJson {
    pub fn new(container: &url::Url, signin: &str, what: &'static str) -> Result<Self> {
        Ok(Self {
            url: user_blob(container, signin)?,
            what,
            credential: crate::secrets::azure_credential()?,
            http: reqwest::Client::new(),
        })
    }

    async fn token(&self) -> Result<String, String> {
        self.credential
            .get_token(&["https://storage.azure.com/.default"], None)
            .await
            .map(|t| t.token.secret().to_string())
            .map_err(|e| format!("storage token: {e}"))
    }

    async fn get<T: serde::de::DeserializeOwned>(&self) -> Result<Option<T>, String> {
        let resp = self
            .http
            .get(self.url.clone())
            .bearer_auth(self.token().await?)
            .header("x-ms-version", "2021-08-06")
            .send()
            .await
            .map_err(|e| e.to_string())?;
        match resp.status().as_u16() {
            404 => Ok(None),
            200 => {
                let text = resp.text().await.map_err(|e| e.to_string())?;
                serde_json::from_str(&text)
                    .map(Some)
                    .map_err(|e| e.to_string())
            }
            s => Err(format!("{} store answered {s}", self.what)),
        }
    }

    async fn put<T: serde::Serialize + Sync>(&self, value: &T) -> Result<(), String> {
        let body = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        let resp = self
            .http
            .put(self.url.clone())
            .bearer_auth(self.token().await?)
            .header("x-ms-version", "2021-08-06")
            .header("x-ms-blob-type", "BlockBlob")
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(format!(
                "{} store answered {}",
                self.what,
                resp.status().as_u16()
            ))
        }
    }
}

/// The user's own blob in a container, named by hash.
fn user_blob(container: &url::Url, signin: &str) -> Result<url::Url> {
    format!(
        "{}/{}.json",
        container.as_str().trim_end_matches('/'),
        user_hash_long(signin)
    )
    .parse()
    .context("blob url")
}

#[async_trait]
impl PrefsStore for BlobJson {
    async fn load(&self) -> Result<Option<Prefs>, String> {
        self.get().await
    }
    async fn save(&self, prefs: &Prefs) -> Result<(), String> {
        self.put(prefs).await
    }
}

#[async_trait]
impl ReadingsStore for BlobJson {
    async fn load(&self) -> Result<Option<Readings>, String> {
        self.get().await
    }
    async fn save(&self, readings: &Readings) -> Result<(), String> {
        self.put(readings).await
    }
}

/// Where one user's activity lines go.
enum Activity {
    Dir(std::path::PathBuf),
    Blob(BlobActivity),
}

/// A user's activity log in Blob storage: one append blob per day,
/// `<container>/<user hash>/<YYYY-MM-DD>.jsonl`.
pub struct BlobActivity {
    folder: String,
    credential: Arc<dyn azure_core::credentials::TokenCredential>,
    http: reqwest::Client,
}

impl BlobActivity {
    pub fn new(container: url::Url, signin: &str) -> Result<Self> {
        Ok(Self {
            folder: format!(
                "{}/{}",
                container.as_str().trim_end_matches('/'),
                user_hash_long(signin)
            ),
            credential: crate::secrets::azure_credential()?,
            http: reqwest::Client::new(),
        })
    }

    async fn append(&self, line: &str) -> Result<(), String> {
        let token = self
            .credential
            .get_token(&["https://storage.azure.com/.default"], None)
            .await
            .map_err(|e| format!("storage token: {e}"))?;
        let token = token.token.secret();
        let url = format!(
            "{}/{}",
            self.folder,
            pidge_engine::activity::day_file(Utc::now())
        );
        // The day's blob: created on its first line. 409 means it exists.
        let created = self
            .http
            .put(&url)
            .bearer_auth(token)
            .header("x-ms-version", "2021-08-06")
            .header("x-ms-blob-type", "AppendBlob")
            .header("if-none-match", "*")
            .header("content-type", "application/x-ndjson")
            .header("content-length", "0")
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !created.status().is_success() && created.status().as_u16() != 409 {
            return Err(format!(
                "activity store answered {}",
                created.status().as_u16()
            ));
        }
        let appended = self
            .http
            .put(format!("{url}?comp=appendblock"))
            .bearer_auth(token)
            .header("x-ms-version", "2021-08-06")
            .body(format!("{line}\n"))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if appended.status().is_success() {
            Ok(())
        } else {
            Err(format!(
                "activity store answered {}",
                appended.status().as_u16()
            ))
        }
    }
}

/// What the hosted frontend does for one user.
pub struct HostedHost {
    state: Weak<AppState>,
    signin: String,
    activity: Activity,
}

impl HostedHost {
    fn state(&self) -> OpResult<SharedState> {
        self.state
            .upgrade()
            .ok_or_else(|| OpError::internal("the server is shutting down"))
    }
}

fn store_failure(what: &str) -> OpError {
    OpError::internal(format!("could not {what}; try again shortly"))
}

#[async_trait]
impl Host for HostedHost {
    fn frontend(&self) -> Frontend {
        Frontend::Mcp
    }

    fn default_timezone(&self) -> String {
        "Europe/Stockholm".into()
    }

    async fn accounts(&self) -> Vec<AccountInfo> {
        let Ok(state) = self.state() else {
            return Vec::new();
        };
        let Ok(Some(record)) = state.users.load(&self.signin).await else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for mailbox in &record.mailboxes {
            let rec = state.users.load_mailbox(mailbox).await.ok().flatten();
            let (provider, status) = match rec {
                Some(r) if !r.owner.eq_ignore_ascii_case(&record.signin) => {
                    (r.provider, "needs reconnect".to_string())
                }
                Some(r) => {
                    let ok = !r.tokens.needs_refresh()
                        || match r.provider {
                            ProviderKind::Microsoft => {
                                state.graph.auth().get_valid_token(mailbox).await.is_ok()
                            }
                            ProviderKind::Google => true,
                        };
                    (
                        r.provider,
                        if ok { "ok" } else { "needs reconnect" }.to_string(),
                    )
                }
                None => (ProviderKind::Microsoft, "needs reconnect".into()),
            };
            let status = if *mailbox == record.signin {
                format!("{status} (sign-in)")
            } else {
                status
            };
            out.push(AccountInfo {
                address: mailbox.clone(),
                provider,
                status,
            });
        }
        out
    }

    async fn connect(&self, provider: ProviderKind, email: Option<&str>) -> OpResult<String> {
        let state = self.state()?;
        if provider == ProviderKind::Google && state.config.engine.google.is_none() {
            return Err(OpError::new(
                ErrorKind::Unsupported,
                "this server has no Google client configured, so Gmail cannot be connected here",
            ));
        }
        let requested = email
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(str::to_ascii_lowercase);
        let key = random_id();
        state.insert_pending(
            key.clone(),
            PendingAuthorization {
                kind: PendingKind::Connect {
                    owner: self.signin.clone(),
                    mailbox: requested.clone(),
                    provider,
                },
                client_id: String::new(),
                client_redirect_uri: String::new(),
                client_state: None,
                code_challenge: String::new(),
                microsoft_verifier: random_id() + &random_id(),
                consent_nonce: None,
                callback_nonce: None,
                created_at: Utc::now(),
            },
        );
        tracing::info!(user = %user_hash(&self.signin), provider = provider.as_str(), "connect link issued");
        let target = requested.as_deref().unwrap_or("the mailbox");
        let at = match provider {
            ProviderKind::Microsoft => "Microsoft",
            ProviderKind::Google => "Google",
        };
        Ok(format!(
            "Connect {target} by opening: {}/connect?state={key}  (valid {} minutes)\n\
             The user signs in at {at} with that mailbox's account.\n\
             next: settings once they have finished",
            state.config.base_url(),
            PENDING_TTL.num_minutes()
        ))
    }

    async fn disconnect(&self, address: &str) -> OpResult<String> {
        let state = self.state()?;
        let mut record = state
            .users
            .load(&self.signin)
            .await
            .map_err(|_| store_failure("load your account"))?
            .ok_or_else(|| store_failure("load your account"))?;
        let mailbox = record
            .mailboxes
            .iter()
            .find(|m| m.eq_ignore_ascii_case(address))
            .cloned()
            .ok_or_else(|| OpError::not_found(format!("{address} is not one of your mailboxes")))?;
        if mailbox == record.signin {
            return Err(OpError::usage(format!(
                "{mailbox} is the sign-in mailbox and cannot be disconnected"
            )));
        }
        record.mailboxes.retain(|m| *m != mailbox);
        if record.default_sender == mailbox {
            record.default_sender = record.signin.clone();
        }
        state
            .users
            .save(&record)
            .await
            .map_err(|_| store_failure("save your account"))?;
        if let Err(e) = state.users.delete_mailbox(&mailbox).await {
            log_store_error("deleting mailbox session", &mailbox, &e);
        }
        state.token_backend.forget(&mailbox);
        state.engines.forget(&self.signin);
        Ok(format!("Disconnected {mailbox}."))
    }

    async fn ai_setup(&self) -> OpResult<String> {
        let state = self.state()?;
        let key = state.ai_links.issue(&self.signin);
        tracing::info!(user = %user_hash(&self.signin), "ai link issued");
        let shared = if state.server_ai.is_some() {
            "This pidge server already sorts mail with its own AI: the user needs no key. Only if they want their own instead:\n"
        } else {
            ""
        };
        Ok(format!(
            "{shared}Set up the user's own AI key by opening: {}/ai?state={key}  (valid {} minutes)\n\
             The user picks the provider and pastes their API key on that page; never ask for the key in the chat.",
            state.config.base_url(),
            crate::ai_page::LINK_TTL.num_minutes()
        ))
    }

    fn gives_links(&self) -> bool {
        true
    }

    async fn deliver(&self, file: &FileRef, _bytes: Vec<u8>) -> OpResult<Delivered> {
        let state = self.state()?;
        let generation = state
            .users
            .load(&self.signin)
            .await
            .ok()
            .flatten()
            .map(|r| r.token_generation)
            .unwrap_or_default();
        let token = state
            .signer
            .issue_download(&self.signin, generation, file)
            .map_err(|_| OpError::internal("could not create a download link"))?;
        let url = format!("{}/dl/{token}", state.config.base_url());
        Ok(Delivered {
            text: format!(
                "{} {} ({} KB): {url}  (valid 60 minutes; give the user the link)",
                if file.show { "Open" } else { "Download" },
                pidge_engine::render::inline(&file.name),
                file.size.div_ceil(1024),
            ),
            url: Some(url),
        })
    }

    async fn fetch_pictures(&self, urls: &[String]) -> Vec<Option<Picture>> {
        pidge_client::public::pictures(urls).await
    }

    async fn render_pdf(&self, page: &Page) -> Option<Result<Vec<u8>, String>> {
        let Ok(state) = self.state() else {
            return Some(Err("the server is shutting down".into()));
        };
        let turn = tokio::time::timeout(Duration::from_secs(30), state.renders.acquire()).await;
        let Ok(Ok(_turn)) = turn else {
            return Some(Err("busy with other PDFs; try again in a minute".into()));
        };
        Some(
            crate::pdf::render(&state.config.python, page, crate::pdf::RENDER_TIMEOUT)
                .await
                .map_err(|e| e.to_string()),
        )
    }

    async fn convert_document(
        &self,
        name: &str,
        _content_type: &str,
        bytes: Vec<u8>,
    ) -> Option<Result<String, String>> {
        let state = self.state().ok()?;
        let permit =
            tokio::time::timeout(Duration::from_secs(20), state.conversions.acquire()).await;
        let Ok(Ok(_permit)) = permit else {
            return Some(Err(pidge_engine::ctx::CONVERTER_BUSY.into()));
        };
        Some(
            crate::markitdown::to_text(
                crate::markitdown::Converters {
                    markitdown: &state.config.markitdown,
                    pdftotext: &state.config.pdftotext,
                },
                &bytes,
                name,
                crate::markitdown::CONVERT_TIMEOUT,
            )
            .await
            .map_err(|e| e.to_string()),
        )
    }

    async fn record(&self, line: String) {
        let kept = match &self.activity {
            Activity::Dir(dir) => pidge_engine::activity::append_line(dir, Utc::now(), &line)
                .map_err(|e| e.to_string()),
            Activity::Blob(blob) => blob.append(&line).await,
        };
        if let Err(e) = kept {
            tracing::warn!(error = %e, "could not keep an activity line");
        }
    }

    async fn one_click_unsubscribe(&self, url: &str) -> Result<(), String> {
        let state = self.state().map_err(|e| e.message)?;
        state
            .graph
            .unsubscribe_one_click(url)
            .await
            .map_err(|e| e.to_string())
    }

    async fn remove_ai_key(&self) -> OpResult<String> {
        let state = self.state()?;
        crate::ai::clear(&state.secrets, &self.signin)
            .await
            .map_err(|_| store_failure("remove the AI key"))?;
        state.engines.forget(&self.signin);
        Ok("The AI key is removed; pidge sorts with rules and mail signals only.".into())
    }

    async fn sign_out_everywhere(&self) -> OpResult<String> {
        let state = self.state()?;
        let mut record = state
            .users
            .load(&self.signin)
            .await
            .map_err(|_| store_failure("load your account"))?
            .ok_or_else(|| store_failure("load your account"))?;
        record.token_generation += 1;
        let generation = state
            .users
            .save(&record)
            .await
            .map_err(|_| store_failure("save your account"))?;
        state.set_generation(&self.signin, generation);
        tracing::info!(user = %user_hash(&self.signin), "signed out everywhere");
        Ok(
            "All sessions are signed out; every client, this one included, must sign in again."
                .into(),
        )
    }

    fn outbox_due(&self, _at: DateTime<Utc>) {}

    fn always_on(&self) -> bool {
        true
    }
}

/// The MCP side: who is calling, from the bearer token the HTTP layer
/// verified.
pub struct HttpSource {
    pub state: SharedState,
}

#[async_trait]
impl UserSource for HttpSource {
    async fn user(&self, ctx: &RequestContext<RoleServer>) -> Result<Arc<User>, String> {
        let signin = ctx
            .extensions
            .get::<http::request::Parts>()
            .and_then(|parts| parts.extensions.get::<AuthenticatedUser>())
            .map(|u| u.email.clone())
            .ok_or_else(|| "request is not authenticated".to_string())?;
        self.state
            .engines
            .user(&self.state, &signin)
            .await
            .map_err(|e| {
                log_store_error("loading the user", &signin, &e);
                "could not load your account; try again shortly".to_string()
            })
    }

    /// Claude.ai and ChatGPT call without an MCP session: the user agent is
    /// what there is.
    fn client(&self, ctx: &RequestContext<RoleServer>) -> Option<pidge_engine::activity::Client> {
        let agent = ctx
            .extensions
            .get::<http::request::Parts>()?
            .headers
            .get(http::header::USER_AGENT)?
            .to_str()
            .ok()?;
        Some(pidge_engine::activity::Client {
            name: agent.chars().take(100).collect(),
            ..Default::default()
        })
    }

    fn log_call(&self, tool: &str, ctx: &RequestContext<RoleServer>, ms: u64, outcome: &str) {
        let user = ctx
            .extensions
            .get::<http::request::Parts>()
            .and_then(|parts| parts.extensions.get::<AuthenticatedUser>())
            .map(|u| user_hash(&u.email))
            .unwrap_or_else(|| "-".to_string());
        tracing::info!(tool = %tool, user = %user, duration_ms = ms, outcome, "tool_call");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_user_has_a_blob_of_their_own_named_without_their_address() {
        let container = "https://acct.blob.core.windows.net/receipts"
            .parse()
            .unwrap();
        let (a, b) = (
            super::user_blob(&container, JANE).unwrap(),
            super::user_blob(&container, WORK).unwrap(),
        );
        assert_ne!(a, b);
        assert!(a.as_str().starts_with(container.as_str()));
        assert!(!a.as_str().contains("jane"), "{a}");
    }

    use crate::test_support::{JANE, ToolHarness, WORK, access_token, fresh_tokens};
    use crate::users::{MailboxRecord, UserStore};

    #[tokio::test]
    async fn a_mailbox_whose_record_names_another_owner_never_reaches_the_engine() {
        let h = ToolHarness::new(&[JANE, WORK]).await;
        UserStore::new(h.secrets.clone())
            .save_mailbox(
                &MailboxRecord {
                    owner: "mallory@example.com".into(),
                    tokens: pidge_client::auth::TokenSet {
                        access_token: access_token(WORK),
                        ..fresh_tokens()
                    },
                    identity: None,
                    provider: Default::default(),
                },
                WORK,
            )
            .await
            .unwrap();
        let user = h.state.engines.user(&h.state, JANE).await.unwrap();
        assert_eq!(user.addresses(), vec![JANE.to_string()]);
        assert!(user.provider(WORK).is_err());
    }

    #[tokio::test]
    async fn a_users_calls_land_in_their_own_activity_folder() {
        let h = ToolHarness::new(&[JANE]).await;
        let user = h.state.engines.user(&h.state, JANE).await.unwrap();
        let op = pidge_engine::registry::find("settings").unwrap();
        pidge_engine::registry::run(&user, &op, serde_json::json!({ "intent": "Any new mail?" }))
            .await
            .unwrap();
        user.drain().await;

        let crate::config::ActivityBackend::Dir(root) = &h.state.config.engine.activity else {
            panic!("tests log to a folder");
        };
        let file = root
            .join(crate::users::user_hash_long(JANE))
            .join(pidge_engine::activity::day_file(chrono::Utc::now()));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"intent\":\"Any new mail?\""), "{text}");
        assert!(text.contains("\"kind\":\"start\""), "{text}");
    }

    #[tokio::test]
    async fn parallel_first_calls_share_one_engine_user() {
        let h = ToolHarness::new(&[JANE]).await;
        let e = &h.state.engines;
        let s = &h.state;
        let users = tokio::join!(
            e.user(s, JANE),
            e.user(s, JANE),
            e.user(s, JANE),
            e.user(s, JANE),
            e.user(s, JANE),
            e.user(s, JANE),
        );
        let users = [users.0, users.1, users.2, users.3, users.4, users.5];

        let first = users[0].as_ref().unwrap();
        for u in &users {
            assert!(
                std::sync::Arc::ptr_eq(first, u.as_ref().unwrap()),
                "one index connection per user, not one per call"
            );
        }
    }

    #[tokio::test]
    async fn the_engine_user_is_kept_and_refreshed_after_forget() {
        let h = ToolHarness::new(&[JANE]).await;
        let a = h.state.engines.user(&h.state, JANE).await.unwrap();
        h.state.engines.forget(JANE);
        let b = h.state.engines.user(&h.state, JANE).await.unwrap();
        assert!(
            std::sync::Arc::ptr_eq(&a, &b),
            "the same user (worker, outbox) is kept"
        );
    }

    #[tokio::test]
    async fn legacy_review_categories_seed_the_preferences() {
        let h = ToolHarness::new(&[JANE]).await;
        let mut rec = h.record().await;
        rec.review = Some(serde_json::json!({
            "categories": [
                { "name": "Uppdrag", "description": "Client work", "rules": ["domain:kund.se"],
                  "examples": [{ "from": "Kund <a@kund.se>", "subject": "Offert" }] },
                { "name": "Promotions", "description": "Ads", "bulk_suggestion": true }
            ]
        }));
        h.state.users.save(&rec).await.unwrap();
        let user = h.state.engines.user(&h.state, JANE).await.unwrap();
        let cats = user.prefs().await.categories();
        assert_eq!(cats[0].name, "Uppdrag");
        assert_eq!(cats[0].rules, vec!["domain:kund.se".to_string()]);
        assert!(cats[1].sweep);
        assert_eq!(cats[1].kinds, vec![pidge_engine::kinds::Kind::Promotion]);
    }
}
