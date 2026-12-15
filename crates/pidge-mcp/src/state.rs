//! Shared, process-wide state handed to every handler.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};

use chrono::{DateTime, Duration, Utc};
use pidge_client::GraphClient;

use crate::config::Config;
use crate::mailbox::SecretTokenBackend;
use crate::oauth::jwt::Signer;
use crate::secrets::SharedSecrets;
use crate::users::{UserStore, log_store_error};

/// Attachment downloads (`GET /dl/…`) allowed per user in any rolling hour.
pub const DOWNLOADS_PER_HOUR: usize = 60;
/// markitdown processes allowed to run at once, across all users.
pub const CONVERSION_SLOTS: usize = 2;
const RATE_WINDOW: StdDuration = StdDuration::from_secs(60 * 60);
/// How long a cached token generation is trusted before it is re-read from
/// the store, so a sign-out recorded elsewhere (an out-of-band edit, or
/// another replica if the app ever scales out) is picked up within this.
pub const GENERATION_TTL: StdDuration = StdDuration::from_secs(5 * 60);

/// What a Microsoft sign-in is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingKind {
    /// An MCP client's OAuth flow: the Microsoft account becomes the
    /// signed-in user (and their first mailbox).
    SignIn,
    /// An `accounts_connect` link: the Microsoft account becomes an
    /// additional mailbox owned by `owner` (a sign-in address). `mailbox`
    /// is the address the link was issued for, when the caller said which:
    /// shown on the confirmation page, preselected at Microsoft, and
    /// enforced at the callback so signing in with a different account
    /// connects nothing instead of the wrong mailbox.
    Connect {
        owner: String,
        mailbox: Option<String>,
        /// Where the mailbox is: Microsoft or Google.
        provider: pidge_core::provider::ProviderKind,
    },
}

/// An authorization the user has started but not finished at Microsoft.
/// Keyed by the `state` we send to Microsoft; lives in memory for minutes.
/// The client fields are empty for [`PendingKind::Connect`], where no OAuth
/// client is waiting.
#[derive(Debug, Clone)]
pub struct PendingAuthorization {
    pub kind: PendingKind,
    pub client_id: String,
    pub client_redirect_uri: String,
    pub client_state: Option<String>,
    pub code_challenge: String,
    pub microsoft_verifier: String,
    /// For [`PendingKind::Connect`]: the nonce set as a cookie by the
    /// confirmation page, which the Continue step must present, so the
    /// Microsoft redirect only happens in a browser that saw the owner.
    /// `None` until that page is shown, and always for sign-ins.
    pub consent_nonce: Option<String>,
    /// The nonce set as a cookie by the Continue step (`/authorize/go`,
    /// `/connect/go`) when it sends the browser to Microsoft; `/callback`
    /// requires the same browser to present it. `None` until then, so a
    /// Microsoft sign-in URL lifted from one browser and opened in another
    /// (a victim's) completes nothing.
    pub callback_nonce: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl PendingAuthorization {
    /// A short label for the flow's kind, for logs.
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            PendingKind::SignIn => "sign-in",
            PendingKind::Connect { .. } => "connect",
        }
    }
}

pub const PENDING_TTL: Duration = Duration::minutes(10);
/// Most pending authorizations held at once; the oldest is evicted beyond
/// it, so unauthenticated `/authorize` calls can't grow the map unbounded.
pub const MAX_PENDING: usize = 1_000;

pub struct AppState {
    pub config: Config,
    pub signer: Signer,
    pub graph: Arc<GraphClient>,
    /// For Google's token endpoint and Gmail.
    pub http: reqwest::Client,
    /// The token backend `graph` uses; held here so a disconnect or a fresh
    /// connect can evict its cached tokens.
    pub token_backend: Arc<SecretTokenBackend>,
    pub users: UserStore,
    /// The secret store `users` reads; also holds each user's AI key.
    pub secrets: SharedSecrets,
    /// Every signed-in user's engine (index, worker, outbox).
    pub engines: crate::engine::Engines,
    /// Links to the page where a user enters their own AI key.
    pub ai_links: crate::ai_page::AiLinks,
    /// A TypeSafe endpoint override: set only by tests (a mock server).
    pub ai_endpoint: Option<String>,
    /// The server's own AI (`Config::ai`), for users without their own key.
    pub server_ai: Option<Arc<ailloy::Client>>,
    /// The server's chat model, which reads receipts. For every user: a key
    /// of their own covers decision models only.
    pub server_chat: Option<Arc<ailloy::Client>>,
    /// Sign-in address → instants of that user's downloads in the last hour.
    pub downloads: Mutex<HashMap<String, Vec<Instant>>>,
    /// Bounds concurrent markitdown runs to [`CONVERSION_SLOTS`].
    pub conversions: tokio::sync::Semaphore,
    /// One mail is rendered to PDF at a time.
    pub renders: tokio::sync::Semaphore,
    pending: Mutex<HashMap<String, PendingAuthorization>>,
    /// `jti` → expiry of authorization codes already redeemed, so a code
    /// can't be replayed inside its two-minute lifetime.
    used_codes: Mutex<HashMap<String, i64>>,
    /// Sign-in address → that user's current token generation and when it
    /// was last read from (or written to) the store; see
    /// [`Self::generation_for`].
    generations: Mutex<HashMap<String, CachedGeneration>>,
    /// Held across the read-check-write of a user's refresh chain by the
    /// token endpoint, so two grants (a client sending the same refresh
    /// twice at once, say) are judged one after the other against what the
    /// first one stored. One lock for all users: grants are rare (about one
    /// per client per hour) and the store round trips are short.
    pub refresh_lock: tokio::sync::Mutex<()>,
}

pub type SharedState = Arc<AppState>;

/// The client of the server's AI config for one capability, its fallbacks
/// behind it; a failover shows in the log.
fn server_ai(config: &ailloy::config::Config, capability: &str) -> Option<Arc<ailloy::Client>> {
    match ailloy::Client::for_capability_in(config, capability) {
        Ok(client) => {
            tracing::info!(capability, nodes = ?client.node_ids(), "server AI ready");
            Some(Arc::new(client.on_failover(|n| {
                tracing::warn!(notice = ?n, "server AI failed over");
            })))
        }
        Err(e) => {
            tracing::error!(capability, error = %e, "server AI could not be set up");
            None
        }
    }
}

/// One [`AppState::generations`] entry.
#[derive(Debug, Clone, Copy)]
struct CachedGeneration {
    generation: u32,
    /// When the value was last confirmed by the store (or set by a
    /// sign-out); trusted for [`GENERATION_TTL`] after that.
    at: Instant,
}

/// The secret store failed while looking up a user's token generation
/// (already logged, redacted, by [`AppState::generation_for`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreFailure;

impl AppState {
    /// `token_backend` must be the backend `graph`'s `AuthClient` was built with.
    pub fn new(
        config: Config,
        signer: Signer,
        graph: GraphClient,
        token_backend: Arc<SecretTokenBackend>,
        secrets: SharedSecrets,
    ) -> Self {
        let ai = |capability| config.ai.as_ref().and_then(|c| server_ai(c, capability));
        let (eval, chat) = (ai("eval"), ai("chat"));
        Self {
            server_ai: eval,
            server_chat: chat,
            config,
            signer,
            graph: Arc::new(graph),
            http: reqwest::Client::builder()
                .user_agent(format!("pidge-mcp/{}", env!("CARGO_PKG_VERSION")))
                .build()
                .unwrap_or_default(),
            token_backend,
            users: UserStore::new(secrets.clone()),
            secrets,
            engines: Default::default(),
            ai_links: Default::default(),
            ai_endpoint: None,
            downloads: Mutex::new(HashMap::new()),
            conversions: tokio::sync::Semaphore::new(CONVERSION_SLOTS),
            renders: tokio::sync::Semaphore::new(1),
            pending: Mutex::new(HashMap::new()),
            used_codes: Mutex::new(HashMap::new()),
            generations: Mutex::new(HashMap::new()),
            refresh_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn insert_pending(&self, state: String, pending: PendingAuthorization) {
        let mut map = self.pending.lock().expect("pending lock");
        let cutoff = Utc::now() - PENDING_TTL;
        map.retain(|_, p| p.created_at > cutoff);
        while map.len() >= MAX_PENDING && !map.contains_key(&state) {
            let Some(oldest) = map
                .iter()
                .min_by_key(|(_, p)| p.created_at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            map.remove(&oldest);
        }
        map.insert(state, pending);
    }

    /// Returns a copy of a live pending authorization without consuming it,
    /// so a connect link can be opened (and retried) before the callback.
    pub fn peek_pending(&self, state: &str) -> Option<PendingAuthorization> {
        let map = self.pending.lock().expect("pending lock");
        map.get(state)
            .filter(|p| p.created_at > Utc::now() - PENDING_TTL)
            .cloned()
    }

    /// Records the confirmation page's cookie nonce on a live pending entry;
    /// replaces any earlier one. No-op if the entry is gone or expired.
    pub fn set_consent_nonce(&self, state: &str, nonce: String) {
        let mut map = self.pending.lock().expect("pending lock");
        if let Some(p) = map
            .get_mut(state)
            .filter(|p| p.created_at > Utc::now() - PENDING_TTL)
        {
            p.consent_nonce = Some(nonce);
        }
    }

    /// Like [`Self::set_consent_nonce`], but only while no browser has gone
    /// on to Microsoft from the entry (no callback nonce yet); `false`, and
    /// no change, once one has, or if the entry is gone or expired.
    pub fn set_consent_nonce_unless_continued(&self, state: &str, nonce: String) -> bool {
        let mut map = self.pending.lock().expect("pending lock");
        match map
            .get_mut(state)
            .filter(|p| p.created_at > Utc::now() - PENDING_TTL)
        {
            Some(p) if p.callback_nonce.is_none() => {
                p.consent_nonce = Some(nonce);
                true
            }
            _ => false,
        }
    }

    /// Records the Continue step's cookie nonce on a live pending entry,
    /// replacing any earlier one. No-op if the entry is gone or expired.
    pub fn set_callback_nonce(&self, state: &str, nonce: String) {
        let mut map = self.pending.lock().expect("pending lock");
        if let Some(p) = map
            .get_mut(state)
            .filter(|p| p.created_at > Utc::now() - PENDING_TTL)
        {
            p.callback_nonce = Some(nonce);
        }
    }

    /// Removes and returns the pending authorization, so a Microsoft
    /// callback can only be consumed once.
    pub fn take_pending(&self, state: &str) -> Option<PendingAuthorization> {
        let mut map = self.pending.lock().expect("pending lock");
        let pending = map.remove(state)?;
        (pending.created_at > Utc::now() - PENDING_TTL).then_some(pending)
    }

    /// Claims one of `user`'s [`DOWNLOADS_PER_HOUR`] downloads in the
    /// rolling hour; `false` when they are used up. Every attempt with a
    /// valid link counts, served or not.
    pub fn reserve_download(&self, user: &str) -> bool {
        claim_in_window(&self.downloads, user, DOWNLOADS_PER_HOUR)
    }

    /// `signin`'s current token generation: tokens carrying any other one
    /// have been signed out. Served from memory for [`GENERATION_TTL`]
    /// after each store read, so the bearer check costs one secret-store
    /// read per user per five minutes. 0 when the user has no record yet.
    /// A store failure is logged (redacted) and returned as
    /// [`StoreFailure`], even if an expired value is still held: callers
    /// fail closed, since without a fresh read nothing says whether the
    /// user signed out.
    pub async fn generation_for(&self, signin: &str) -> Result<u32, StoreFailure> {
        self.generation_at(signin, Instant::now()).await
    }

    /// [`Self::generation_for`] as of `now`, so tests can move the clock.
    async fn generation_at(&self, signin: &str, now: Instant) -> Result<u32, StoreFailure> {
        let key = signin.to_ascii_lowercase();
        if let Some(cached) = self.generations.lock().expect("generations lock").get(&key)
            && now.saturating_duration_since(cached.at) < GENERATION_TTL
        {
            return Ok(cached.generation);
        }
        let generation = match self.users.load(&key).await {
            Ok(record) => record.map_or(0, |r| r.token_generation),
            Err(e) => {
                log_store_error("loading token generation", &key, &e);
                return Err(StoreFailure);
            }
        };
        // Don't let a lookup that raced a sign-out overwrite the newer value.
        Ok(self.remember_generation(key, generation, now))
    }

    /// Records `signin`'s new token generation (after a sign-out everywhere).
    /// Like the stored value, the cached one only ever goes up.
    pub fn set_generation(&self, signin: &str, generation: u32) {
        self.remember_generation(signin.to_ascii_lowercase(), generation, Instant::now());
    }

    /// Caches `generation` for `key` as of `at`, never lowering what is
    /// already cached; returns the cached value.
    fn remember_generation(&self, key: String, generation: u32, at: Instant) -> u32 {
        let mut map = self.generations.lock().expect("generations lock");
        let entry = map
            .entry(key)
            .or_insert(CachedGeneration { generation, at });
        entry.generation = entry.generation.max(generation);
        entry.at = entry.at.max(at);
        entry.generation
    }

    /// Returns `false` if this code id was already redeemed.
    pub fn mark_code_used(&self, jti: &str, exp: i64) -> bool {
        let mut map = self.used_codes.lock().expect("used codes lock");
        let now = Utc::now().timestamp();
        map.retain(|_, e| *e > now);
        map.insert(jti.to_string(), exp).is_none()
    }

    /// Undoes [`Self::mark_code_used`] for a code whose redemption failed
    /// afterwards (the store couldn't record the new refresh chain), so the
    /// client can retry it.
    pub fn unmark_code_used(&self, jti: &str) {
        self.used_codes.lock().expect("used codes lock").remove(jti);
    }
}

/// Records one event for `user` unless they already had `cap` in the last
/// [`RATE_WINDOW`]; `false` when refused.
fn claim_in_window(counter: &Mutex<HashMap<String, Vec<Instant>>>, user: &str, cap: usize) -> bool {
    let mut map = counter.lock().expect("rate counter lock");
    let events = map.entry(user.to_string()).or_default();
    events.retain(|at| at.elapsed() < RATE_WINDOW);
    if events.len() >= cap {
        return false;
    }
    events.push(Instant::now());
    true
}

#[cfg(test)]
mod tests {
    use crate::test_support::ToolHarness;

    use std::time::{Duration, Instant};

    use super::{
        DOWNLOADS_PER_HOUR, GENERATION_TTL, MAX_PENDING, PendingAuthorization, PendingKind,
        StoreFailure,
    };
    use crate::test_support::{FlakySecrets, LogCapture, assert_no_address};
    use crate::users::UserStore;

    fn pending_at(created_at: chrono::DateTime<chrono::Utc>) -> PendingAuthorization {
        PendingAuthorization {
            kind: PendingKind::SignIn,
            client_id: String::new(),
            client_redirect_uri: String::new(),
            client_state: None,
            code_challenge: String::new(),
            microsoft_verifier: String::new(),
            consent_nonce: None,
            callback_nonce: None,
            created_at,
        }
    }

    #[tokio::test]
    async fn the_pending_map_is_capped_by_evicting_the_oldest() {
        let h = ToolHarness::new(&["jane@example.com"]).await;
        let start = chrono::Utc::now() - chrono::Duration::minutes(5);
        for i in 0..MAX_PENDING {
            h.state.insert_pending(
                format!("s{i}"),
                pending_at(start + chrono::Duration::milliseconds(i as i64)),
            );
        }
        assert!(h.state.peek_pending("s0").is_some());
        h.state
            .insert_pending("new".into(), pending_at(chrono::Utc::now()));
        assert!(h.state.peek_pending("new").is_some());
        assert!(h.state.peek_pending("s0").is_none(), "oldest evicted");
        assert!(h.state.peek_pending("s1").is_some());
        assert_eq!(h.state.pending.lock().unwrap().len(), MAX_PENDING);
        // Replacing an existing key evicts nothing.
        h.state
            .insert_pending("s1".into(), pending_at(chrono::Utc::now()));
        assert!(h.state.peek_pending("s2").is_some());
    }

    #[tokio::test]
    async fn one_users_download_budget_does_not_touch_anothers() {
        let h = ToolHarness::new(&["jane@example.com"]).await;
        for _ in 0..DOWNLOADS_PER_HOUR {
            assert!(h.state.reserve_download("jane@example.com"));
        }
        assert!(!h.state.reserve_download("jane@example.com"));
        assert!(h.state.reserve_download("anna@example.com"));
    }

    #[tokio::test]
    async fn cached_generations_are_re_read_after_the_ttl() {
        const JANE: &str = "jane@example.com";
        // Captured (and checked) like every other test that reaches
        // `log_store_error`: an uncaptured hit on that callsite would race
        // tracing's global interest cache with the tests that capture it.
        let (logs, _guard) = LogCapture::start();
        let h = ToolHarness::new(&[JANE]).await;
        let flaky = FlakySecrets::new(h.secrets.clone());
        let (state, _) = h.over(flaky.clone());
        let users = UserStore::new(h.secrets.clone());
        let t0 = Instant::now();
        let second = Duration::from_secs(1);

        assert_eq!(state.generation_at(JANE, t0).await, Ok(0));

        // Bumped behind this process's back (another replica, a vault edit).
        let mut record = users.load(JANE).await.unwrap().unwrap();
        record.token_generation = 2;
        users.save(&record).await.unwrap();
        let fresh = t0 + GENERATION_TTL - second;
        assert_eq!(
            state.generation_at(JANE, fresh).await,
            Ok(0),
            "still cached"
        );
        let expired = t0 + GENERATION_TTL + second;
        assert_eq!(state.generation_at(JANE, expired).await, Ok(2), "re-read");

        // A failed re-read fails closed rather than serving the stale value…
        flaky.fail_reads(true);
        let within = expired + GENERATION_TTL - second;
        assert_eq!(state.generation_at(JANE, within).await, Ok(2));
        let later = expired + GENERATION_TTL + second;
        assert_eq!(state.generation_at(JANE, later).await, Err(StoreFailure));
        assert_eq!(state.generation_at(JANE, later).await, Err(StoreFailure));
        let logged = logs.text();
        assert!(logged.contains("loading token generation"), "{logged}");
        assert_no_address("log", &logged);
        // …and recovers on the next successful read.
        flaky.fail_reads(false);
        assert_eq!(state.generation_at(JANE, later).await, Ok(2));
    }
}
