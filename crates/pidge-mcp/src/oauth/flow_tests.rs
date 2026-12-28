//! End-to-end tests of the authorization server with Microsoft mocked:
//! register → authorize (consent page) → authorize/go → callback → token →
//! MCP request.

use std::collections::HashSet;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use pidge_client::{AuthClient, GraphClient};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::app::build_router;
use crate::config::{Config, SecretsBackend};
use crate::mailbox::SecretTokenBackend;
use crate::oauth::jwt::{Signer, pkce_challenge, random_bytes};
use crate::secrets::{FileSecrets, SharedSecrets, mailbox_secret_name};
use crate::state::{AppState, PendingAuthorization, PendingKind, SharedState};
use crate::test_support::FlakySecrets;
use crate::users::{Identity, UserRecord, UserStore};

const PUBLIC: &str = "http://localhost:8080";
const CLIENT_REDIRECT: &str = "http://localhost:9999/cb";

struct Harness {
    app: Router,
    microsoft: MockServer,
    state: SharedState,
    secrets: SharedSecrets,
    secrets_dir: tempfile::TempDir,
    /// The key `state.signer` signs with, for hand-built tokens.
    key: Vec<u8>,
    /// The store `state` reads and writes through; wraps `secrets`, and can
    /// be told to fail.
    flaky: Arc<FlakySecrets>,
}

const TENANT: &str = "tenant-1";

/// The object id the mocked Microsoft gives the account `upn`.
fn oid_for(upn: &str) -> String {
    format!("oid-{}", upn.to_ascii_lowercase())
}

fn identity_for(upn: &str) -> Identity {
    Identity {
        tid: TENANT.into(),
        oid: oid_for(upn),
    }
}

/// An unsigned ID token carrying `claims`, shaped like Microsoft's.
fn id_token(claims: serde_json::Value) -> String {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!(
        "{}.{}.{}",
        URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#),
        URL_SAFE_NO_PAD.encode(claims.to_string()),
        URL_SAFE_NO_PAD.encode("dummy-signature")
    )
}

/// Microsoft signs in as `signed_in_email` (its principal name and `mail`).
async fn harness(signed_in_email: &str) -> Harness {
    harness_with(signed_in_email, signed_in_email, &oid_for(signed_in_email)).await
}

/// Microsoft signs in as the account with principal name `upn`, profile
/// `mail` attribute `mail`, and ID-token object id `oid`.
async fn harness_with(upn: &str, mail: &str, oid: &str) -> Harness {
    let microsoft = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.0/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "MS_AT", "refresh_token": "MS_RT", "expires_in": 3600,
            "id_token": id_token(serde_json::json!({ "tid": TENANT, "oid": oid })),
        })))
        .mount(&microsoft)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "u1", "userPrincipalName": upn, "mail": mail
        })))
        .mount(&microsoft)
        .await;

    let secrets_dir = tempfile::tempdir().unwrap();
    let secrets: SharedSecrets = Arc::new(FileSecrets::new(secrets_dir.path()).unwrap());
    let config = Config {
        port: 8080,
        public_url: Url::parse(PUBLIC).unwrap(),
        allowed_emails: HashSet::from([
            "jane@example.com".to_string(),
            "anna@example.com".to_string(),
        ]),
        secrets: SecretsBackend::File {
            dir: secrets_dir.path().to_path_buf(),
        },
        markitdown: "markitdown".into(),
        pdftotext: "pdftotext".into(),
        python: "python3".into(),
        alt_hosts: Vec::new(),
        legacy_issuers: Vec::new(),
        log_format: crate::config::LogFormat::Text,
        redirect_hosts: Vec::new(),
        ai: None,
        engine: Default::default(),
    };
    let key = random_bytes(32);
    let signer = Signer::new(&key, PUBLIC, format!("{PUBLIC}/mcp")).unwrap();
    let token_backend = Arc::new(SecretTokenBackend::new(secrets.clone()));
    let auth = AuthClient::for_test("cid", microsoft.uri()).with_backend(token_backend.clone());
    let graph = GraphClient::for_test(auth, format!("{}/v1.0", microsoft.uri()));
    let flaky = FlakySecrets::new(secrets.clone());
    let state = Arc::new(AppState::new(
        config,
        signer,
        graph,
        token_backend,
        flaky.clone(),
    ));
    Harness {
        app: build_router(state.clone(), CancellationToken::new()),
        microsoft,
        state,
        secrets,
        secrets_dir,
        key,
        flaky,
    }
}

/// Like [`harness`], but the router's `Host` allowlist also accepts
/// `alt_hosts` (see `PIDGE_MCP_ALT_HOSTS`). No sign-in flow is needed for
/// this harness's tests, so access tokens are minted directly from
/// `h.state.signer`.
async fn harness_with_alt_hosts(alt_hosts: Vec<String>) -> Harness {
    harness_with_hosts(alt_hosts, Vec::new()).await
}

/// Like [`harness_with_alt_hosts`], also accepting tokens and `resource`
/// values of `legacy_issuers` (see `PIDGE_MCP_LEGACY_ISSUERS`), wired the
/// way `main` wires them.
async fn harness_with_hosts(alt_hosts: Vec<String>, legacy_issuers: Vec<String>) -> Harness {
    let microsoft = MockServer::start().await;
    let secrets_dir = tempfile::tempdir().unwrap();
    let secrets: SharedSecrets = Arc::new(FileSecrets::new(secrets_dir.path()).unwrap());
    let config = Config {
        port: 8080,
        public_url: Url::parse(PUBLIC).unwrap(),
        allowed_emails: HashSet::from(["jane@example.com".to_string()]),
        secrets: SecretsBackend::File {
            dir: secrets_dir.path().to_path_buf(),
        },
        markitdown: "markitdown".into(),
        pdftotext: "pdftotext".into(),
        python: "python3".into(),
        alt_hosts,
        legacy_issuers: legacy_issuers.clone(),
        log_format: crate::config::LogFormat::Text,
        redirect_hosts: Vec::new(),
        ai: None,
        engine: Default::default(),
    };
    let key = random_bytes(32);
    let signer = Signer::new(&key, PUBLIC, format!("{PUBLIC}/mcp"))
        .unwrap()
        .with_legacy_issuers(legacy_issuers);
    let token_backend = Arc::new(SecretTokenBackend::new(secrets.clone()));
    let auth = AuthClient::for_test("cid", microsoft.uri()).with_backend(token_backend.clone());
    let graph = GraphClient::for_test(auth, format!("{}/v1.0", microsoft.uri()));
    let flaky = FlakySecrets::new(secrets.clone());
    let state = Arc::new(AppState::new(
        config,
        signer,
        graph,
        token_backend,
        flaky.clone(),
    ));
    Harness {
        app: build_router(state.clone(), CancellationToken::new()),
        microsoft,
        state,
        secrets,
        secrets_dir,
        key,
        flaky,
    }
}

/// The callback nonce [`pending_stub`] entries carry, as if their Continue
/// step had run; [`callback`] presents it.
const STUB_CALLBACK_NONCE: &str = "stub-callback-nonce";

/// A pending entry with no OAuth client attached, as `accounts_connect`
/// makes, whose Continue step has already sent a browser to Microsoft.
fn pending_stub() -> PendingAuthorization {
    PendingAuthorization {
        kind: PendingKind::SignIn,
        client_id: String::new(),
        client_redirect_uri: String::new(),
        client_state: None,
        code_challenge: String::new(),
        microsoft_verifier: "stub-verifier".into(),
        consent_nonce: None,
        callback_nonce: Some(STUB_CALLBACK_NONCE.into()),
        created_at: chrono::Utc::now(),
    }
}

/// `GET /callback?{query}` from the browser [`pending_stub`]'s Continue
/// step sent to Microsoft (it presents [`STUB_CALLBACK_NONCE`]).
async fn callback(h: &Harness, query: &str) -> axum::response::Response {
    get_with_cookie(
        h,
        &format!("/callback?{query}"),
        &format!("pidge_callback={STUB_CALLBACK_NONCE}"),
    )
    .await
}

/// The `name=value` of the first cookie `resp` sets.
fn set_cookie(resp: &axum::response::Response) -> String {
    resp.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

async fn body_json(resp: axum::response::Response) -> serde_json::Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
}

fn query(url: &str, key: &str) -> Option<String> {
    Url::parse(url)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

async fn register(app: &Router) -> String {
    register_named(app, "test").await
}

/// Registration is deterministic for identical metadata (same signed claims),
/// so a distinct client needs distinct metadata.
async fn register_named(app: &Router, name: &str) -> String {
    let resp = app
        .clone()
        .oneshot(
            Request::post("/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({"redirect_uris":[CLIENT_REDIRECT],"client_name":name})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    body_json(resp).await["client_id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn authorize_uri(client_id: &str, verifier: &str) -> String {
    format!(
        "/authorize?response_type=code&client_id={}&redirect_uri={}&state=client-state&code_challenge={}&code_challenge_method=S256",
        urlenc(client_id),
        urlenc(CLIENT_REDIRECT),
        pkce_challenge(verifier)
    )
}

/// Opens `/authorize` and returns the consent page's Continue path and the
/// cookie it set (`name=value`).
async fn consent(h: &Harness, client_id: &str, verifier: &str) -> (String, String) {
    let resp = get(h, &authorize_uri(client_id, verifier)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp.headers().get(header::LOCATION).is_none());
    let cookie = resp.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let page = body_text(resp).await;
    let at = page.find("/authorize/go?state=").expect("Continue link");
    let go = page[at..].split('"').next().unwrap().to_string();
    (go, cookie)
}

/// Runs authorize → consent → authorize/go → callback and returns the
/// callback's response (a redirect carrying the client's code on success).
async fn sign_in(h: &Harness, client_id: &str, verifier: &str) -> axum::response::Response {
    let (go, cookie) = consent(h, client_id, verifier).await;
    let resp = get_with_cookie(h, &go, &cookie).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        location.starts_with(&h.microsoft.uri()),
        "redirects to Microsoft"
    );
    assert_eq!(
        query(&location, "redirect_uri").unwrap(),
        format!("{PUBLIC}/callback")
    );
    let ms_state = query(&location, "state").unwrap();
    let callback_cookie = set_cookie(&resp);
    assert!(
        callback_cookie.starts_with("pidge_callback="),
        "{callback_cookie}"
    );

    get_with_cookie(
        h,
        &format!("/callback?code=ms-code&state={ms_state}"),
        &callback_cookie,
    )
    .await
}

fn urlenc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

async fn redeem(app: &Router, form: &str) -> (StatusCode, serde_json::Value) {
    let resp = app
        .clone()
        .oneshot(
            Request::post("/token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(form.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    (status, body_json(resp).await)
}

async fn mcp_initialize(app: &Router, bearer: Option<&str>) -> StatusCode {
    mcp_initialize_with_host(app, bearer, "localhost:8080").await
}

async fn mcp_initialize_with_host(app: &Router, bearer: Option<&str>, host: &str) -> StatusCode {
    let mut req = Request::post("/mcp")
        .header(header::HOST, host)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream");
    if let Some(b) = bearer {
        req = req.header(header::AUTHORIZATION, format!("Bearer {b}"));
    }
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}});
    app.clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn full_flow_for_allowed_user() {
    let h = harness("Jane@Example.com").await;
    let client_id = register(&h.app).await;
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

    let resp = sign_in(&h, &client_id, verifier).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_string();
    assert!(location.starts_with(CLIENT_REDIRECT));
    assert_eq!(query(&location, "state").as_deref(), Some("client-state"));
    let code = query(&location, "code").expect("code in redirect");

    // The sign-in stored the mailbox refresh token under the lower-cased address.
    let stored = std::fs::read_to_string(
        h.secrets_dir
            .path()
            .join(mailbox_secret_name("jane@example.com")),
    )
    .unwrap();
    assert!(stored.contains("MS_RT"));
    let users = UserStore::new(h.secrets.clone());
    let mailbox = users
        .load_mailbox("jane@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mailbox.owner, "jane@example.com");
    assert_eq!(mailbox.identity, Some(identity_for("jane@example.com")));
    let rec = users.load("jane@example.com").await.unwrap().unwrap();
    assert_eq!(
        rec,
        UserRecord {
            identity: Some(identity_for("jane@example.com")),
            ..UserRecord::new("jane@example.com")
        }
    );

    // Wrong verifier fails, right verifier succeeds, replay fails.
    let (status, body) = redeem(
        &h.app,
        &format!("grant_type=authorization_code&client_id={}&code={}&code_verifier=wrong&redirect_uri={}", urlenc(&client_id), urlenc(&code), urlenc(CLIENT_REDIRECT)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_grant");

    let form = format!(
        "grant_type=authorization_code&client_id={}&code={}&code_verifier={verifier}&redirect_uri={}",
        urlenc(&client_id),
        urlenc(&code),
        urlenc(CLIENT_REDIRECT)
    );
    let (status, body) = redeem(&h.app, &form).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let access = body["access_token"].as_str().unwrap().to_string();
    let refresh = body["refresh_token"].as_str().unwrap().to_string();
    assert_eq!(body["token_type"], "Bearer");

    let (status, body) = redeem(&h.app, &form).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error_description"], "code already used");

    // The access token opens the MCP endpoint; garbage and nothing do not.
    assert_eq!(mcp_initialize(&h.app, Some(&access)).await, StatusCode::OK);
    assert_eq!(
        mcp_initialize(&h.app, Some("garbage")).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(mcp_initialize(&h.app, None).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        mcp_initialize(&h.app, Some(&refresh)).await,
        StatusCode::UNAUTHORIZED,
        "refresh token is not a bearer"
    );

    // Refresh grant issues a new pair; another client's id is rejected.
    let (status, body) = redeem(
        &h.app,
        &format!(
            "grant_type=refresh_token&client_id={}&refresh_token={}",
            urlenc(&client_id),
            urlenc(&refresh)
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["access_token"].as_str().is_some());

    let other_client = register_named(&h.app, "other").await;
    assert_ne!(other_client, client_id);
    let (status, body) = redeem(
        &h.app,
        &format!(
            "grant_type=refresh_token&client_id={}&refresh_token={}",
            urlenc(&other_client),
            urlenc(&refresh)
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_grant");
}

#[tokio::test]
async fn alternate_hosts_are_accepted() {
    let h = harness_with_alt_hosts(vec!["alt.test".into()]).await;
    let access = h
        .state
        .signer
        .issue_access("jane@example.com", "mail", 0)
        .unwrap();

    assert_eq!(
        mcp_initialize_with_host(&h.app, Some(&access), "alt.test").await,
        StatusCode::OK,
        "an alt host is accepted"
    );
    let blocked = mcp_initialize_with_host(&h.app, Some(&access), "evil.test").await;
    assert!(
        blocked.is_client_error(),
        "a host outside the allowlist is rejected: {blocked}"
    );
}

#[tokio::test]
async fn user_not_on_allowlist_is_refused_and_nothing_is_stored() {
    let h = harness("mallory@example.com").await;
    let client_id = register(&h.app).await;
    let resp = sign_in(
        &h,
        &client_id,
        "verifier-verifier-verifier-verifier-verifier",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(
        !h.secrets_dir
            .path()
            .join(mailbox_secret_name("mallory@example.com"))
            .exists()
    );
}

#[tokio::test]
async fn microsoft_callback_state_is_single_use() {
    let h = harness("jane@example.com").await;
    let client_id = register(&h.app).await;
    let resp = sign_in(
        &h,
        &client_id,
        "verifier-verifier-verifier-verifier-verifier",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let resp = callback(&h, "code=x&state=unknown").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn unregistered_redirect_uri_never_redirects() {
    let h = harness("jane@example.com").await;
    let client_id = register(&h.app).await;
    let uri = format!(
        "/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge=abc&code_challenge_method=S256",
        urlenc(&client_id),
        urlenc("http://localhost:9999/other")
    );
    let resp = h
        .app
        .clone()
        .oneshot(Request::get(&uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn sign_in_creates_user_record_with_owner_stamp() {
    let h = harness("jane@example.com").await;
    let client_id = register(&h.app).await;
    let resp = sign_in(
        &h,
        &client_id,
        "verifier-verifier-verifier-verifier-verifier",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let users = UserStore::new(h.secrets.clone());
    let rec = users.load("jane@example.com").await.unwrap().unwrap();
    assert_eq!(rec.mailboxes, vec!["jane@example.com"]);
    assert_eq!(
        users
            .load_mailbox("jane@example.com")
            .await
            .unwrap()
            .unwrap()
            .owner,
        "jane@example.com"
    );
}

#[tokio::test]
async fn sign_in_keeps_an_existing_user_record() {
    let h = harness("jane@example.com").await;
    let users = UserStore::new(h.secrets.clone());
    let mut rec = UserRecord::new("jane@example.com");
    rec.mailboxes.push("second@example.com".into());
    rec.timezone = "Europe/London".into();
    rec.identity = Some(identity_for("jane@example.com"));
    users.save(&rec).await.unwrap();
    let client_id = register(&h.app).await;
    let resp = sign_in(
        &h,
        &client_id,
        "verifier-verifier-verifier-verifier-verifier",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(users.load("jane@example.com").await.unwrap().unwrap(), rec);
}

#[tokio::test]
async fn sign_in_refuses_a_mailbox_another_user_connected() {
    let h = harness("jane@example.com").await;
    let users = UserStore::new(h.secrets.clone());
    users
        .save_mailbox(
            &crate::users::MailboxRecord {
                owner: "mallory@example.com".into(),
                tokens: pidge_client::auth::TokenSet {
                    access_token: "a".into(),
                    refresh_token: "MALLORY_RT".into(),
                    expires_at: chrono::Utc::now(),
                    scope: None,
                },
                identity: None,
                provider: Default::default(),
            },
            "jane@example.com",
        )
        .await
        .unwrap();
    let client_id = register(&h.app).await;
    let resp = sign_in(
        &h,
        &client_id,
        "verifier-verifier-verifier-verifier-verifier",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let mailbox = users
        .load_mailbox("jane@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mailbox.owner, "mallory@example.com", "record untouched");
    assert!(users.load("jane@example.com").await.unwrap().is_none());
}

#[tokio::test]
async fn connect_invalidates_the_owners_read_cache() {
    let h = harness("second@example.com").await; // Microsoft mock signs in as second@…
    h.state.insert_pending(
        "s1".into(),
        PendingAuthorization {
            kind: PendingKind::Connect {
                owner: "jane@example.com".into(),
                mailbox: None,
                provider: Default::default(),
            },
            ..pending_stub()
        },
    );
    UserStore::new(h.secrets.clone())
        .save(&UserRecord::new("jane@example.com"))
        .await
        .unwrap();

    let resp = callback(&h, "code=x&state=s1").await;
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn connect_binds_second_mailbox_to_owner_and_refuses_foreign_ownership() {
    let h = harness("second@example.com").await; // Microsoft mock signs in as second@…
    let state = h.state.clone();
    state.insert_pending(
        "s1".into(),
        PendingAuthorization {
            kind: PendingKind::Connect {
                owner: "jane@example.com".into(),
                mailbox: None,
                provider: Default::default(),
            },
            ..pending_stub()
        },
    );
    UserStore::new(h.secrets.clone())
        .save(&UserRecord::new("jane@example.com"))
        .await
        .unwrap();
    let resp = callback(&h, "code=x&state=s1").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let page = body_text(resp).await;
    assert!(
        page.contains("is connected to the pidge account jane@example.com"),
        "{page}"
    );
    let rec = UserStore::new(h.secrets.clone())
        .load("jane@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        rec.mailboxes,
        vec!["jane@example.com", "second@example.com"]
    );
    assert_eq!(
        UserStore::new(h.secrets.clone())
            .load_mailbox("second@example.com")
            .await
            .unwrap()
            .unwrap()
            .owner,
        "jane@example.com"
    );
    // Anna, another allowed user, tries to connect the same mailbox.
    UserStore::new(h.secrets.clone())
        .save(&UserRecord::new("anna@example.com"))
        .await
        .unwrap();
    state.insert_pending(
        "s2".into(),
        PendingAuthorization {
            kind: PendingKind::Connect {
                owner: "anna@example.com".into(),
                mailbox: None,
                provider: Default::default(),
            },
            ..pending_stub()
        },
    );
    let resp = callback(&h, "code=x&state=s2").await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let anna = UserStore::new(h.secrets.clone())
        .load("anna@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(anna.mailboxes, vec!["anna@example.com"]);
}

fn connect_pending(owner: &str) -> PendingAuthorization {
    PendingAuthorization {
        kind: PendingKind::Connect {
            owner: owner.into(),
            mailbox: None,
            provider: Default::default(),
        },
        ..pending_stub()
    }
}

/// A connect link as `accounts_connect` mints it: no browser has opened it
/// or gone on to Microsoft yet.
fn link_pending(owner: &str) -> PendingAuthorization {
    PendingAuthorization {
        callback_nonce: None,
        ..connect_pending(owner)
    }
}

async fn get(h: &Harness, uri: &str) -> axum::response::Response {
    h.app
        .clone()
        .oneshot(Request::get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn get_with_cookie(h: &Harness, uri: &str, cookie: &str) -> axum::response::Response {
    h.app
        .clone()
        .oneshot(
            Request::get(uri)
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn body_text(resp: axum::response::Response) -> String {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn connect_link_confirms_the_owner_then_goes_to_microsoft() {
    let h = harness("second@example.com").await;
    h.state
        .insert_pending("s1".into(), link_pending("jane@example.com"));

    // The link first shows whose pidge account the mailbox will join.
    let resp = get(&h, "/connect?state=s1").await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp.headers().get(header::LOCATION).is_none());
    let set_cookie = resp.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    assert!(set_cookie.contains("Path=/connect"), "{set_cookie}");
    let cookie = set_cookie.split(';').next().unwrap().to_string(); // "pidge_connect=<nonce>"
    let page = body_text(resp).await;
    assert!(
        page.contains("connect a mailbox to the pidge account jane@example.com"),
        "{page}"
    );
    assert!(
        page.contains(&format!("{PUBLIC}/connect/go?state=s1")),
        "{page}"
    );

    // Continue goes to Microsoft with the link's state and verifier, but
    // only when the browser presents the confirmation page's cookie.
    let resp = get_with_cookie(&h, "/connect/go?state=s1", &cookie).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_string();
    assert!(location.starts_with(&h.microsoft.uri()));
    assert_eq!(query(&location, "state").as_deref(), Some("s1"));
    assert_eq!(
        query(&location, "code_challenge").unwrap(),
        pkce_challenge("stub-verifier")
    );
    assert_eq!(
        query(&location, "redirect_uri").unwrap(),
        format!("{PUBLIC}/callback")
    );
    assert!(h.state.peek_pending("s1").is_some(), "link still usable");
}

#[tokio::test]
async fn connect_go_requires_the_confirmation_cookie() {
    let h = harness("second@example.com").await;
    h.state
        .insert_pending("s1".into(), link_pending("jane@example.com"));

    // Handed the Continue URL directly, having never seen the confirmation.
    let resp = get(&h, "/connect/go?state=s1").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(resp.headers().get(header::LOCATION).is_none());
    let resp = get_with_cookie(&h, "/connect/go?state=s1", "pidge_connect=guess").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Someone else's browser saw the confirmation; a different nonce still fails.
    let resp = get(&h, "/connect?state=s1").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = get_with_cookie(&h, "/connect/go?state=s1", "pidge_connect=wrong-nonce").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(resp.headers().get(header::LOCATION).is_none());
}

#[tokio::test]
async fn connect_link_refuses_unknown_expired_and_sign_in_states() {
    let h = harness("second@example.com").await;
    h.state.insert_pending("signin".into(), pending_stub());
    h.state.insert_pending(
        "old".into(),
        PendingAuthorization {
            created_at: chrono::Utc::now() - chrono::Duration::minutes(11),
            ..connect_pending("jane@example.com")
        },
    );
    for path in ["/connect", "/connect/go"] {
        for query in ["", "?state=nope", "?state=signin", "?state=old"] {
            let uri = format!("{path}{query}");
            let resp = get(&h, &uri).await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{uri}");
            assert!(resp.headers().get(header::LOCATION).is_none(), "{uri}");
        }
    }
}

#[tokio::test]
async fn connect_failures_render_a_page_instead_of_redirecting() {
    let h = harness("second@example.com").await;
    h.state
        .insert_pending("denied".into(), connect_pending("jane@example.com"));
    let resp = callback(&h, "error=access_denied&state=denied").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(resp.headers().get(header::LOCATION).is_none());

    // Microsoft refuses the code: a higher-priority mock overrides the harness's.
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.0/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": "invalid_grant", "error_description": "bad code"
        })))
        .with_priority(1)
        .mount(&h.microsoft)
        .await;
    h.state
        .insert_pending("badcode".into(), connect_pending("jane@example.com"));
    let resp = callback(&h, "code=x&state=badcode").await;
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(resp.headers().get(header::LOCATION).is_none());
    assert!(
        UserStore::new(h.secrets.clone())
            .load_mailbox("second@example.com")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn connect_refuses_another_users_sign_in_identity() {
    // Anna is on the allowlist, so her Microsoft account is her own pidge
    // user and can't become one of Jane's mailboxes.
    let h = harness("anna@example.com").await;
    let users = UserStore::new(h.secrets.clone());
    users
        .save(&UserRecord::new("jane@example.com"))
        .await
        .unwrap();
    h.state
        .insert_pending("s1".into(), connect_pending("jane@example.com"));
    let resp = callback(&h, "code=x&state=s1").await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(
        users
            .load_mailbox("anna@example.com")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        users
            .load("jane@example.com")
            .await
            .unwrap()
            .unwrap()
            .mailboxes,
        vec!["jane@example.com"]
    );
}

#[tokio::test]
async fn connect_refuses_an_owner_no_longer_on_the_allowlist() {
    let h = harness("second@example.com").await;
    h.state
        .insert_pending("s1".into(), connect_pending("mallory@example.com"));
    let resp = callback(&h, "code=x&state=s1").await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(
        UserStore::new(h.secrets.clone())
            .load_mailbox("second@example.com")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn profile_read_failure_logs_only_the_status() {
    use crate::test_support::{LogCapture, assert_no_address};

    let h = harness("jane@example.com").await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": {"code": "x", "message": "no profile for jane@example.com"}
        })))
        .with_priority(1)
        .mount(&h.microsoft)
        .await;
    let client_id = register(&h.app).await;
    let (logs, _guard) = LogCapture::start();
    let resp = sign_in(
        &h,
        &client_id,
        "verifier-verifier-verifier-verifier-verifier",
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::SEE_OTHER,
        "error goes back to the client"
    );
    let logged = logs.text();
    assert!(
        logged.contains("reading signed-in profile failed"),
        "{logged}"
    );
    assert_no_address("logs", &logged);
}

// ---------------------------------------------------------------------------
// Sign-in consent page
// ---------------------------------------------------------------------------

#[tokio::test]
async fn authorize_shows_a_consent_page_naming_the_client_and_host() {
    let h = harness("jane@example.com").await;
    let client_id = register_named(&h.app, "Sneaky <b>App</b>").await;
    let resp = get(
        &h,
        &authorize_uri(&client_id, "verifier-verifier-verifier-verifier"),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp.headers().get(header::LOCATION).is_none());
    let set_cookie = resp.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.starts_with("pidge_authorize="), "{set_cookie}");
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    assert!(set_cookie.contains("SameSite=Lax"), "{set_cookie}");
    assert!(set_cookie.contains("Max-Age=600"), "{set_cookie}");
    assert!(set_cookie.contains("Path=/authorize"), "{set_cookie}");
    let page = body_text(resp).await;
    assert!(
        page.contains("Sign in to pidge for Sneaky &lt;b&gt;App&lt;/b&gt; at localhost?"),
        "{page}"
    );
    assert!(page.contains("Continue only if you started this from that app."));
    assert!(
        page.contains(&format!("{PUBLIC}/authorize/go?state=")),
        "{page}"
    );
}

#[tokio::test]
async fn authorize_go_needs_the_consent_cookie() {
    let h = harness("jane@example.com").await;
    let client_id = register(&h.app).await;
    let (go, cookie) = consent(&h, &client_id, "verifier-verifier-verifier-verifier").await;
    let key = query(&format!("{PUBLIC}{go}"), "state").unwrap();

    // Handed the Continue URL directly, never having seen the page.
    let resp = get(&h, &go).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(resp.headers().get(header::LOCATION).is_none());
    let resp = get_with_cookie(&h, &go, "pidge_authorize=guess").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(resp.headers().get(header::LOCATION).is_none());
    // A connect link's cookie doesn't stand in for it.
    let other = cookie.replacen("pidge_authorize", "pidge_connect", 1);
    let resp = get_with_cookie(&h, &go, &other).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let resp = get_with_cookie(&h, &go, &cookie).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_string();
    assert!(location.starts_with(&h.microsoft.uri()), "{location}");
    assert_eq!(query(&location, "state").as_deref(), Some(key.as_str()));
    let pending = h.state.peek_pending(&key).expect("still pending");
    assert_eq!(
        query(&location, "code_challenge").unwrap(),
        pkce_challenge(&pending.microsoft_verifier)
    );
}

#[tokio::test]
async fn authorize_go_refuses_unknown_and_connect_states() {
    let h = harness("jane@example.com").await;
    h.state
        .insert_pending("conn".into(), connect_pending("jane@example.com"));
    for uri in [
        "/authorize/go",
        "/authorize/go?state=nope",
        "/authorize/go?state=conn",
    ] {
        let resp = get_with_cookie(&h, uri, "pidge_authorize=x").await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{uri}");
        assert!(resp.headers().get(header::LOCATION).is_none(), "{uri}");
    }
}

// ---------------------------------------------------------------------------
// Identity: principal name only, pinned to tid + oid
// ---------------------------------------------------------------------------

fn assert_nothing_stored(h: &Harness, addresses: &[&str]) {
    for a in addresses {
        assert!(
            !h.secrets_dir.path().join(mailbox_secret_name(a)).exists(),
            "mailbox secret for {a}"
        );
        assert!(
            !h.secrets_dir
                .path()
                .join(crate::users::user_secret_name(a))
                .exists(),
            "user record for {a}"
        );
    }
}

#[tokio::test]
async fn sign_in_ignores_a_mail_attribute_set_to_an_allowlisted_address() {
    // A foreign tenant's admin sets `mail` on their own account to Jane's
    // address; the principal name gives them away.
    let h = harness_with("mallory@evil.example", "jane@example.com", "oid-mallory").await;
    let client_id = register(&h.app).await;
    let resp = sign_in(&h, &client_id, "verifier-verifier-verifier-verifier").await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(resp.headers().get(header::LOCATION).is_none());
    assert_nothing_stored(&h, &["jane@example.com", "mallory@evil.example"]);
}

#[tokio::test]
async fn sign_in_with_a_different_object_id_than_the_pinned_one_is_refused() {
    let h = harness_with("jane@example.com", "jane@example.com", "oid-impostor").await;
    let users = UserStore::new(h.secrets.clone());
    let rec = UserRecord {
        identity: Some(identity_for("jane@example.com")),
        ..UserRecord::new("jane@example.com")
    };
    users.save(&rec).await.unwrap();
    let client_id = register(&h.app).await;
    let resp = sign_in(&h, &client_id, "verifier-verifier-verifier-verifier").await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(
        body_text(resp)
            .await
            .contains("could not verify the Microsoft account")
    );
    assert!(
        users
            .load_mailbox("jane@example.com")
            .await
            .unwrap()
            .is_none(),
        "no tokens stored"
    );
    assert_eq!(users.load("jane@example.com").await.unwrap().unwrap(), rec);
}

#[tokio::test]
async fn sign_in_refuses_a_mailbox_pinned_to_a_different_account() {
    let h = harness_with("jane@example.com", "jane@example.com", "oid-impostor").await;
    let users = UserStore::new(h.secrets.clone());
    users
        .save_mailbox(
            &crate::users::MailboxRecord {
                owner: "jane@example.com".into(),
                tokens: pidge_client::auth::TokenSet {
                    access_token: "a".into(),
                    refresh_token: "JANE_RT".into(),
                    expires_at: chrono::Utc::now(),
                    scope: None,
                },
                identity: Some(identity_for("jane@example.com")),
                provider: Default::default(),
            },
            "jane@example.com",
        )
        .await
        .unwrap();
    let client_id = register(&h.app).await;
    let resp = sign_in(&h, &client_id, "verifier-verifier-verifier-verifier").await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let mailbox = users
        .load_mailbox("jane@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mailbox.tokens.refresh_token, "JANE_RT", "tokens untouched");
    assert!(users.load("jane@example.com").await.unwrap().is_none());
}

#[tokio::test]
async fn a_record_from_before_pinning_is_pinned_at_the_next_sign_in() {
    let h = harness("jane@example.com").await;
    let users = UserStore::new(h.secrets.clone());
    let mut rec = UserRecord::new("jane@example.com");
    rec.timezone = "Europe/London".into();
    users.save(&rec).await.unwrap();

    let client_id = register(&h.app).await;
    let resp = sign_in(&h, &client_id, "verifier-verifier-verifier-verifier").await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let pinned = users.load("jane@example.com").await.unwrap().unwrap();
    assert_eq!(pinned.identity, Some(identity_for("jane@example.com")));
    assert_eq!(pinned.timezone, "Europe/London", "the rest is kept");

    // The same account signs in again: still fine.
    let resp = sign_in(&h, &client_id, "verifier-verifier-verifier-verifier").await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp.headers()[header::LOCATION].to_str().unwrap();
    assert!(location.starts_with(CLIENT_REDIRECT), "{location}");
}

#[tokio::test]
async fn sign_in_without_an_id_token_is_refused() {
    let h = harness("jane@example.com").await;
    Mock::given(method("POST"))
        .and(path("/oauth2/v2.0/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "MS_AT", "refresh_token": "MS_RT", "expires_in": 3600,
            "id_token": id_token(serde_json::json!({ "tid": TENANT })),
        })))
        .with_priority(1)
        .mount(&h.microsoft)
        .await;
    let client_id = register(&h.app).await;
    let resp = sign_in(&h, &client_id, "verifier-verifier-verifier-verifier").await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(
        body_text(resp)
            .await
            .contains("could not verify the Microsoft account")
    );
    assert_nothing_stored(&h, &["jane@example.com"]);
}

#[tokio::test]
async fn connect_binds_the_principal_name_and_pins_its_identity() {
    // `mail` claims Anna's (allowlisted) address; the account is second@….
    let h = harness_with("second@example.com", "anna@example.com", "oid-second").await;
    let users = UserStore::new(h.secrets.clone());
    users
        .save(&UserRecord::new("jane@example.com"))
        .await
        .unwrap();
    h.state
        .insert_pending("s1".into(), connect_pending("jane@example.com"));
    let resp = callback(&h, "code=x&state=s1").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let mailbox = users
        .load_mailbox("second@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mailbox.owner, "jane@example.com");
    assert_eq!(
        mailbox.identity,
        Some(Identity {
            tid: TENANT.into(),
            oid: "oid-second".into()
        })
    );
    assert!(
        users
            .load_mailbox("anna@example.com")
            .await
            .unwrap()
            .is_none()
    );

    // Another account under the same name can't take the mailbox over.
    let h2 = harness_with("second@example.com", "second@example.com", "oid-other").await;
    let users2 = UserStore::new(h2.secrets.clone());
    users2
        .save(&UserRecord::new("jane@example.com"))
        .await
        .unwrap();
    users2
        .save_mailbox(&mailbox, "second@example.com")
        .await
        .unwrap();
    h2.state
        .insert_pending("s2".into(), connect_pending("jane@example.com"));
    let resp = callback(&h2, "code=x&state=s2").await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        users2
            .load_mailbox("second@example.com")
            .await
            .unwrap()
            .unwrap()
            .identity,
        mailbox.identity
    );
}

#[tokio::test]
async fn microsoft_error_text_never_reaches_the_log() {
    use crate::test_support::{LogCapture, assert_no_address};

    let h = harness("second@example.com").await;
    let (logs, _guard) = LogCapture::start();
    h.state
        .insert_pending("denied".into(), connect_pending("jane@example.com"));
    let resp = callback(
        &h,
        "error=access_denied&error_description=user%20jane%40example.com%20cancelled&state=denied",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    Mock::given(method("POST"))
        .and(path("/oauth2/v2.0/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": "invalid_grant",
            "error_description": "code for jane@example.com was already redeemed"
        })))
        .with_priority(1)
        .mount(&h.microsoft)
        .await;
    h.state
        .insert_pending("badcode".into(), connect_pending("jane@example.com"));
    let resp = callback(&h, "code=x&state=badcode").await;
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);

    let logged = logs.text();
    assert!(logged.contains("access_denied"), "{logged}");
    assert!(
        logged.contains("redeeming Microsoft code failed"),
        "{logged}"
    );
    assert!(logged.contains("400"), "{logged}");
    assert!(!logged.contains("cancelled"), "{logged}");
    assert!(!logged.contains("already redeemed"), "{logged}");
    assert_no_address("logs", &logged);
}

/// Signs `h`'s user in with a fresh client and redeems the code; returns
/// `(client_id, access, refresh)`.
async fn sign_in_and_redeem(h: &Harness) -> (String, String, String) {
    sign_in_and_redeem_as(h, "test").await
}

/// [`sign_in_and_redeem`] with a client registered under `name`, so two
/// names give two distinct clients.
async fn sign_in_and_redeem_as(h: &Harness, name: &str) -> (String, String, String) {
    let client_id = register_named(&h.app, name).await;
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let resp = sign_in(h, &client_id, verifier).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp.headers()[header::LOCATION].to_str().unwrap();
    let code = query(location, "code").expect("code in redirect");
    let (status, body) = redeem(
        &h.app,
        &format!(
            "grant_type=authorization_code&client_id={}&code={}&code_verifier={verifier}&redirect_uri={}",
            urlenc(&client_id),
            urlenc(&code),
            urlenc(CLIENT_REDIRECT)
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (
        client_id,
        body["access_token"].as_str().unwrap().to_string(),
        body["refresh_token"].as_str().unwrap().to_string(),
    )
}

async fn refresh_grant(
    h: &Harness,
    client_id: &str,
    refresh: &str,
) -> (StatusCode, serde_json::Value) {
    redeem(
        &h.app,
        &format!(
            "grant_type=refresh_token&client_id={}&refresh_token={}",
            urlenc(client_id),
            urlenc(refresh)
        ),
    )
    .await
}

#[tokio::test]
async fn sign_out_everywhere_revokes_access_and_refresh_tokens() {
    let h = harness("jane@example.com").await;
    let (client_id, access, refresh) = sign_in_and_redeem(&h).await;
    assert_eq!(mcp_initialize(&h.app, Some(&access)).await, StatusCode::OK);

    let user = h
        .state
        .engines
        .user(&h.state, "jane@example.com")
        .await
        .unwrap();
    let op = pidge_engine::registry::find("settings").unwrap();
    let out = pidge_engine::registry::run(
        &user,
        &op,
        serde_json::json!({ "action": "sign_out_everywhere" }),
    )
    .await
    .unwrap()
    .text;
    assert!(out.contains("All sessions are signed out"), "{out}");

    assert_eq!(
        mcp_initialize(&h.app, Some(&access)).await,
        StatusCode::UNAUTHORIZED,
        "old access token is revoked"
    );
    let (status, body) = refresh_grant(&h, &client_id, &refresh).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_grant");
    assert_eq!(body["error_description"], "session was signed out");

    // A fresh sign-in gets tokens of the new generation, which work.
    let (client_id, access, refresh) = sign_in_and_redeem(&h).await;
    assert_eq!(mcp_initialize(&h.app, Some(&access)).await, StatusCode::OK);
    let (status, body) = refresh_grant(&h, &client_id, &refresh).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Signs arbitrary `claims` with `key`, as a server from before token
/// generations would have.
fn sign_raw(claims: serde_json::Value, key: &[u8]) -> String {
    jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &claims,
        &jsonwebtoken::EncodingKey::from_secret(key).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn tokens_without_a_generation_claim_are_generation_zero() {
    let h = harness("jane@example.com").await;
    UserStore::new(h.secrets.clone())
        .save(&UserRecord::new("jane@example.com"))
        .await
        .unwrap();

    let now = chrono::Utc::now().timestamp();
    let old_access = sign_raw(
        serde_json::json!({
            "typ": "access", "jti": "j1", "iss": PUBLIC, "aud": format!("{PUBLIC}/mcp"),
            "sub": "jane@example.com", "iat": now, "exp": now + 600, "scope": "mail",
        }),
        &h.key,
    );
    assert_eq!(
        mcp_initialize(&h.app, Some(&old_access)).await,
        StatusCode::OK
    );

    let client_id = register(&h.app).await;
    let old_refresh = sign_raw(
        serde_json::json!({
            "typ": "refresh", "jti": "j2", "sub": "jane@example.com",
            "client_id": client_id, "exp": now + 600,
        }),
        &h.key,
    );
    let (status, body) = refresh_grant(&h, &client_id, &old_refresh).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Once the user's generation moves on, the old-format tokens stop working.
    let mut rec = UserRecord::new("jane@example.com");
    rec.token_generation = 1;
    UserStore::new(h.secrets.clone()).save(&rec).await.unwrap();
    h.state.set_generation("jane@example.com", 1);
    assert_eq!(
        mcp_initialize(&h.app, Some(&old_access)).await,
        StatusCode::UNAUTHORIZED
    );
    let (status, body) = refresh_grant(&h, &client_id, &old_refresh).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_grant");
}

const LEGACY: &str = "https://ca-old.example.test";

/// After a domain cutover a client configured with the old resource keeps
/// working: its old access token is accepted at `/mcp`, and it can refresh
/// (and authorize) naming the old resource, getting tokens for the new one.
#[tokio::test]
async fn legacy_issuer_tokens_and_resource_keep_working_after_cutover() {
    let h = harness_with_hosts(Vec::new(), vec![LEGACY.to_string()]).await;
    let jane = "jane@example.com";

    // (2) An access token minted before the cutover: legacy iss and aud.
    let now = chrono::Utc::now().timestamp();
    let legacy_access = sign_raw(
        serde_json::json!({
            "typ": "access", "jti": "j1", "iss": LEGACY, "aud": format!("{LEGACY}/mcp"),
            "sub": jane, "iat": now, "exp": now + 600, "scope": "mail", "gen": 0,
        }),
        &h.key,
    );
    assert_eq!(
        mcp_initialize(&h.app, Some(&legacy_access)).await,
        StatusCode::OK
    );
    // An issuer that was never configured is still refused.
    let foreign_access = sign_raw(
        serde_json::json!({
            "typ": "access", "jti": "j2", "iss": "https://evil.test",
            "aud": "https://evil.test/mcp", "sub": jane, "iat": now, "exp": now + 600,
            "scope": "mail", "gen": 0,
        }),
        &h.key,
    );
    assert_eq!(
        mcp_initialize(&h.app, Some(&foreign_access)).await,
        StatusCode::UNAUTHORIZED
    );

    // (1) A refresh naming the legacy resource succeeds, and the new access
    // token is for the current issuer and resource.
    let client_id = register(&h.app).await;
    let refresh = h.state.signer.issue_refresh(jane, &client_id, 0).unwrap();
    let (status, body) = redeem(
        &h.app,
        &format!(
            "grant_type=refresh_token&client_id={}&refresh_token={}&resource={}",
            urlenc(&client_id),
            urlenc(&refresh),
            urlenc(&format!("{LEGACY}/mcp"))
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let access = body["access_token"].as_str().unwrap();
    let claims = h.state.signer.verify_access(access).unwrap();
    assert_eq!(claims.iss, PUBLIC);
    assert_eq!(claims.aud, format!("{PUBLIC}/mcp"));
    assert_eq!(mcp_initialize(&h.app, Some(access)).await, StatusCode::OK);

    // Any other resource is still refused.
    let (status, body) = redeem(
        &h.app,
        &format!(
            "grant_type=refresh_token&client_id={}&refresh_token={}&resource={}",
            urlenc(&client_id),
            urlenc(&refresh),
            urlenc("https://evil.test/mcp")
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "invalid_target");

    // /authorize accepts the legacy resource too (the consent page, not an
    // error redirect).
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let uri = format!(
        "{}&resource={}",
        authorize_uri(&client_id, verifier),
        urlenc(&format!("{LEGACY}/mcp"))
    );
    let resp = get(&h, &uri).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let uri = format!(
        "{}&resource={}",
        authorize_uri(&client_id, verifier),
        urlenc("https://evil.test/mcp")
    );
    let resp = get(&h, &uri).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(
        resp.headers().get(header::LOCATION).is_none(),
        "no redirect before consent"
    );
}

#[tokio::test]
async fn token_generation_lookups_fail_closed_while_the_store_is_down() {
    let h = harness("jane@example.com").await;
    // Anna has never been looked up, so her generation isn't cached.
    let anna = "anna@example.com";
    let client_id = register(&h.app).await;
    let access = h.state.signer.issue_access(anna, "mail", 0).unwrap();
    let refresh = h.state.signer.issue_refresh(anna, &client_id, 0).unwrap();
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let code = h
        .state
        .signer
        .issue_code(anna, &client_id, CLIENT_REDIRECT, &pkce_challenge(verifier))
        .unwrap();
    let code_form = format!(
        "grant_type=authorization_code&client_id={}&code={}&code_verifier={verifier}&redirect_uri={}",
        urlenc(&client_id),
        urlenc(&code),
        urlenc(CLIENT_REDIRECT)
    );

    h.flaky.fail_reads(true);
    assert_eq!(
        mcp_initialize(&h.app, Some(&access)).await,
        StatusCode::UNAUTHORIZED,
        "no token is accepted while the generation is unknown"
    );
    for (status, body) in [
        refresh_grant(&h, &client_id, &refresh).await,
        redeem(&h.app, &code_form).await,
    ] {
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["error"], "temporarily_unavailable");
        assert_eq!(body["error_description"], "try again shortly");
        assert!(body.get("access_token").is_none());
    }

    // Recovered: everything works, the code included (it wasn't burnt).
    h.flaky.fail_reads(false);
    assert_eq!(mcp_initialize(&h.app, Some(&access)).await, StatusCode::OK);
    let (status, body) = refresh_grant(&h, &client_id, &refresh).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = redeem(&h.app, &code_form).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Once cached, a store outage no longer matters to the bearer check.
    h.flaky.fail_reads(true);
    assert_eq!(mcp_initialize(&h.app, Some(&access)).await, StatusCode::OK);
}

#[tokio::test]
async fn store_failures_during_the_generation_lookup_log_no_address() {
    let (logs, _guard) = crate::test_support::LogCapture::start();
    let h = harness("jane@example.com").await;
    let access = h
        .state
        .signer
        .issue_access("jane@example.com", "mail", 0)
        .unwrap();
    h.flaky.fail_reads(true);
    assert_eq!(
        mcp_initialize(&h.app, Some(&access)).await,
        StatusCode::UNAUTHORIZED
    );
    let logged = logs.text();
    assert!(logged.contains("loading token generation"), "{logged}");
    crate::test_support::assert_no_address("log", &logged);
}

#[tokio::test]
async fn http_request_log_line_has_method_route_status_and_latency() {
    let (logs, _guard) = crate::test_support::LogCapture::start();
    let h = harness("jane@example.com").await;

    let status = h
        .app
        .clone()
        .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
        .await
        .unwrap()
        .status();
    assert_eq!(status, StatusCode::OK);

    let logged = logs.text();
    let lines: Vec<&str> = logged
        .lines()
        .filter(|l| l.contains("http_request"))
        .collect();
    assert_eq!(lines.len(), 1, "{logged}");
    let line = lines[0];
    assert!(line.contains("GET"), "{line}");
    assert!(line.contains("/healthz"), "{line}");
    assert!(line.contains("status") && line.contains("200"), "{line}");
    assert!(line.contains("latency_ms"), "{line}");
}

#[tokio::test]
async fn http_request_log_line_redacts_download_tokens() {
    let (logs, _guard) = crate::test_support::LogCapture::start();
    let h = harness("jane@example.com").await;

    let _ = h
        .app
        .clone()
        .oneshot(
            Request::get("/dl/some-signed-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    let logged = logs.text();
    assert!(!logged.contains("some-signed-token"), "{logged}");
    assert!(logged.contains("/dl/<redacted>"), "{logged}");
}

#[tokio::test]
async fn http_request_log_line_names_the_route_template_or_unmatched() {
    let (logs, _guard) = crate::test_support::LogCapture::start();
    let h = harness("jane@example.com").await;

    // Variants axum doesn't route to `/dl/{token}`, and a path the caller
    // made up: none of them may reach the log verbatim.
    for path in [
        "/DL/secret-token-1",
        "/%64l/secret-token-2",
        "/dl",
        "/made-up/secret-token-3",
    ] {
        let status = get(&h, path).await.status();
        assert!(!status.is_success(), "{path}: {status}");
    }
    // A matched route with a query string, and the nested MCP service.
    let _ = get(&h, "/authorize?client_id=secret-token-4").await;
    assert_eq!(mcp_initialize(&h.app, None).await, StatusCode::UNAUTHORIZED);

    let logged = logs.text();
    let lines: Vec<&str> = logged
        .lines()
        .filter(|l| l.contains("http_request"))
        .collect();
    assert_eq!(lines.len(), 6, "{logged}");
    for line in &lines[..4] {
        assert!(line.contains("<unmatched>"), "{line}");
    }
    assert!(lines[4].contains("route=/authorize "), "{}", lines[4]);
    assert!(lines[5].contains("route=/mcp "), "{}", lines[5]);
    assert!(!logged.contains("secret-token"), "{logged}");
    assert!(!logged.contains("made-up"), "{logged}");
}

fn connect_pending_for(owner: &str, mailbox: &str) -> PendingAuthorization {
    PendingAuthorization {
        kind: PendingKind::Connect {
            owner: owner.into(),
            mailbox: Some(mailbox.into()),
            provider: Default::default(),
        },
        ..pending_stub()
    }
}

#[tokio::test]
async fn connect_link_names_the_mailbox_and_preselects_it_at_microsoft() {
    let h = harness("second@example.com").await;
    h.state.insert_pending(
        "s1".into(),
        connect_pending_for("jane@example.com", "second@example.com"),
    );

    let resp = get(&h, "/connect?state=s1").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = resp.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let page = body_text(resp).await;
    assert!(
        page.contains(
            "connect the mailbox second@example.com to the pidge account jane@example.com"
        ),
        "{page}"
    );
    assert!(page.contains("sign in as second@example.com"), "{page}");

    let resp = get_with_cookie(&h, "/connect/go?state=s1", &cookie).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(
        query(&location, "login_hint").as_deref(),
        Some("second@example.com")
    );
    assert_eq!(
        query(&location, "prompt").as_deref(),
        Some("select_account")
    );
}

#[tokio::test]
async fn connect_link_without_a_mailbox_sends_no_login_hint() {
    let h = harness("second@example.com").await;
    h.state
        .insert_pending("s1".into(), link_pending("jane@example.com"));
    let resp = get(&h, "/connect?state=s1").await;
    let cookie = resp.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let resp = get_with_cookie(&h, "/connect/go?state=s1", &cookie).await;
    let location = resp.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_string();
    assert!(query(&location, "login_hint").is_none(), "{location}");
}

#[tokio::test]
async fn connect_refuses_a_sign_in_with_a_different_mailbox_than_the_link_was_for() {
    // Microsoft mock signs in as second@…, but the link was for work@….
    let h = harness("second@example.com").await;
    h.state.insert_pending(
        "s1".into(),
        connect_pending_for("jane@example.com", "work@example.com"),
    );
    UserStore::new(h.secrets.clone())
        .save(&UserRecord::new("jane@example.com"))
        .await
        .unwrap();
    let resp = callback(&h, "code=x&state=s1").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let page = body_text(resp).await;
    assert!(
        page.contains("This link was for work@example.com"),
        "{page}"
    );
    assert!(
        page.contains("signed in at Microsoft as second@example.com"),
        "{page}"
    );
    assert!(page.contains("Nothing was connected"), "{page}");
    // Neither mailbox was bound.
    let rec = UserStore::new(h.secrets.clone())
        .load("jane@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rec.mailboxes, vec!["jane@example.com"]);
    assert!(
        UserStore::new(h.secrets.clone())
            .load_mailbox("second@example.com")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn connect_accepts_the_named_mailbox_regardless_of_case() {
    let h = harness("second@example.com").await;
    h.state.insert_pending(
        "s1".into(),
        connect_pending_for("jane@example.com", "Second@Example.com"),
    );
    UserStore::new(h.secrets.clone())
        .save(&UserRecord::new("jane@example.com"))
        .await
        .unwrap();
    let resp = callback(&h, "code=x&state=s1").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let page = body_text(resp).await;
    assert!(
        page.contains("is connected to the pidge account jane@example.com"),
        "{page}"
    );
}

/// The attack the callback cookie exists for: someone starts a sign-in in
/// their own browser, takes the Microsoft URL its Continue step redirects
/// to, and gets the victim to open it. The victim signs in at Microsoft,
/// which sends them to `/callback` with the starter's state.
#[tokio::test]
async fn a_sign_in_finished_in_another_browser_stores_nothing_and_issues_no_code() {
    let h = harness("jane@example.com").await;
    let client_id = register(&h.app).await;
    let verifier = "verifier-verifier-verifier-verifier-verifier";
    let (go, cookie) = consent(&h, &client_id, verifier).await;
    let resp = get_with_cookie(&h, &go, &cookie).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_string();
    let ms_state = query(&location, "state").unwrap();
    let callback_cookie = set_cookie(&resp);
    assert!(
        callback_cookie.starts_with("pidge_callback="),
        "{callback_cookie}"
    );
    let set = resp.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(set.contains("Path=/callback"), "{set}");
    assert!(set.contains("HttpOnly"), "{set}");
    assert!(set.contains("SameSite=Lax"), "{set}");

    // The victim's browser has no cookie for this flow…
    let resp = get(&h, &format!("/callback?code=ms-code&state={ms_state}")).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(
        resp.headers().get(header::LOCATION).is_none(),
        "never redirects to the (possibly hostile) client"
    );
    let page = body_text(resp).await;
    assert!(page.contains("different browser"), "{page}");
    assert_nothing_stored(&h, &["jane@example.com"]);

    // …and the state was consumed, so even the starter can't finish it now.
    let resp = get_with_cookie(
        &h,
        &format!("/callback?code=ms-code&state={ms_state}"),
        &callback_cookie,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_nothing_stored(&h, &["jane@example.com"]);

    // A guessed cookie is no better than none.
    let (go, cookie) = consent(&h, &client_id, verifier).await;
    let resp = get_with_cookie(&h, &go, &cookie).await;
    let location = resp.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_string();
    let ms_state = query(&location, "state").unwrap();
    let resp = get_with_cookie(
        &h,
        &format!("/callback?code=ms-code&state={ms_state}"),
        "pidge_callback=guess",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_nothing_stored(&h, &["jane@example.com"]);
}

/// Same for connect links: a pidge user who lifts the Microsoft URL from
/// their own connect flow can't have someone else's sign-in bind that
/// mailbox to them.
#[tokio::test]
async fn a_connect_finished_in_another_browser_connects_nothing() {
    let h = harness("second@example.com").await;
    let users = UserStore::new(h.secrets.clone());
    users
        .save(&UserRecord::new("jane@example.com"))
        .await
        .unwrap();
    h.state.insert_pending(
        "s1".into(),
        PendingAuthorization {
            callback_nonce: None,
            ..connect_pending("jane@example.com")
        },
    );
    let resp = get(&h, "/connect?state=s1").await;
    let cookie = set_cookie(&resp);
    let resp = get_with_cookie(&h, "/connect/go?state=s1", &cookie).await;
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    assert!(set_cookie(&resp).starts_with("pidge_callback="));

    let resp = get(&h, "/callback?code=x&state=s1").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(body_text(resp).await.contains("different browser"));
    assert!(
        users
            .load_mailbox("second@example.com")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        users
            .load("jane@example.com")
            .await
            .unwrap()
            .unwrap()
            .mailboxes,
        vec!["jane@example.com"]
    );
}

/// A pending entry whose Continue step never ran (no Microsoft URL was
/// ever issued for it) can't be completed by a callback at all.
#[tokio::test]
async fn a_callback_for_a_flow_that_never_went_through_continue_is_refused() {
    let h = harness("second@example.com").await;
    UserStore::new(h.secrets.clone())
        .save(&UserRecord::new("jane@example.com"))
        .await
        .unwrap();
    h.state.insert_pending(
        "s1".into(),
        PendingAuthorization {
            callback_nonce: None,
            ..connect_pending("jane@example.com")
        },
    );
    let resp = callback(&h, "code=x&state=s1").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(
        UserStore::new(h.secrets.clone())
            .load_mailbox("second@example.com")
            .await
            .unwrap()
            .is_none()
    );
}

// ---------------------------------------------------------------------------
// Redirect allowlist, no redirect before consent, connect links
// ---------------------------------------------------------------------------

async fn register_uris(app: &Router, uris: &[&str]) -> (StatusCode, serde_json::Value) {
    let resp = app
        .clone()
        .oneshot(
            Request::post("/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({"redirect_uris": uris, "client_name": "x"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    (status, body_json(resp).await)
}

#[tokio::test]
async fn register_accepts_only_allowlisted_redirect_hosts() {
    let h = harness("jane@example.com").await;
    for ok in [
        "https://claude.ai/api/mcp/auth_callback",
        "https://chatgpt.com/connector_platform_oauth_redirect",
        "http://127.0.0.1:33418/callback",
        "http://[::1]:9000/cb",
    ] {
        let (status, body) = register_uris(&h.app, &[ok]).await;
        assert_eq!(status, StatusCode::CREATED, "{ok}: {body}");
    }
    for bad in [
        "https://evil.example/cb",
        "https://claude.ai.evil.example/cb",
        "http://claude.ai/cb",
    ] {
        let (status, body) = register_uris(&h.app, &[CLIENT_REDIRECT, bad]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(body["error"], "invalid_redirect_uri");
    }
    let many: Vec<String> = (0..11)
        .map(|i| format!("http://localhost:{}/cb", 9000 + i))
        .collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let (status, body) = register_uris(&h.app, &many).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_redirect_uri");
    let (status, _) = register_uris(&h.app, &many[..10]).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn a_client_registered_before_the_allowlist_cannot_authorize() {
    let h = harness("jane@example.com").await;
    // Signed by this server before the allowlist existed: still verifies.
    let evil = "https://evil.example/cb";
    let client_id = h
        .state
        .signer
        .issue_client(vec![evil.into()], Some("Old".into()))
        .unwrap();
    let uri = format!(
        "/authorize?response_type=code&client_id={}&redirect_uri={}&state=s&code_challenge=abc&code_challenge_method=S256",
        urlenc(&client_id),
        urlenc(evil)
    );
    let resp = get(&h, &uri).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(resp.headers().get(header::LOCATION).is_none());
    assert!(resp.headers().get(header::SET_COOKIE).is_none());
    assert!(body_text(resp).await.contains("not allowed"));
}

#[tokio::test]
async fn authorize_errors_render_a_page_instead_of_redirecting() {
    let h = harness("jane@example.com").await;
    let client_id = register(&h.app).await;
    let base = format!(
        "/authorize?client_id={}&redirect_uri={}&state=s",
        urlenc(&client_id),
        urlenc(CLIENT_REDIRECT)
    );
    for rest in [
        "&response_type=token&code_challenge=abc&code_challenge_method=S256",
        "&response_type=code",
        "&response_type=code&code_challenge=abc",
        "&response_type=code&code_challenge=abc&code_challenge_method=plain",
        "&response_type=code&code_challenge=abc&code_challenge_method=S256&resource=https%3A%2F%2Fevil.test%2Fmcp",
    ] {
        let resp = get(&h, &format!("{base}{rest}")).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{rest}");
        assert!(resp.headers().get(header::LOCATION).is_none(), "{rest}");
        assert_eq!(
            resp.headers()[header::CONTENT_SECURITY_POLICY],
            crate::oauth::pages::CONTENT_SECURITY_POLICY,
            "{rest}"
        );
    }
}

#[tokio::test]
async fn consent_and_error_pages_carry_the_security_headers() {
    let h = harness("jane@example.com").await;
    let client_id = register(&h.app).await;
    let consent = get(&h, &authorize_uri(&client_id, "verifier-verifier")).await;
    let expired = get(&h, "/connect?state=nope").await;
    let dl = get(&h, "/dl/not-a-token").await;
    for resp in [consent, expired, dl] {
        let headers = resp.headers();
        assert_eq!(
            headers[header::CONTENT_SECURITY_POLICY],
            "default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; form-action 'self'; frame-ancestors 'none'"
        );
        assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
    }
}

#[tokio::test]
async fn a_connect_link_without_a_mailbox_binds_to_the_first_browser_that_continues() {
    let h = harness("second@example.com").await;
    h.state
        .insert_pending("s1".into(), link_pending("jane@example.com"));
    // The chat app's link preview, then the user's own browser: the
    // preview takes nothing.
    let preview = get(&h, "/connect?state=s1").await;
    assert_eq!(preview.status(), StatusCode::OK);
    let user = get(&h, "/connect?state=s1").await;
    assert_eq!(user.status(), StatusCode::OK);
    let cookie = set_cookie(&user);
    let go = get_with_cookie(&h, "/connect/go?state=s1", &cookie).await;
    assert_eq!(go.status(), StatusCode::SEE_OTHER);

    // From then on the link is that browser's: another is told so.
    let other = get(&h, "/connect?state=s1").await;
    assert_eq!(other.status(), StatusCode::BAD_REQUEST);
    assert!(other.headers().get(header::SET_COOKIE).is_none());
    assert!(body_text(other).await.contains("already opened"));
    let other_go = get_with_cookie(&h, "/connect/go?state=s1", &set_cookie(&preview)).await;
    assert_eq!(other_go.status(), StatusCode::BAD_REQUEST);

    // The user's browser can reload it, keeping its nonce, and continue.
    let again = get_with_cookie(&h, "/connect?state=s1", &cookie).await;
    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(set_cookie(&again), cookie);
    let go = get_with_cookie(&h, "/connect/go?state=s1", &cookie).await;
    assert_eq!(go.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn a_connect_link_naming_its_mailbox_can_be_reopened_elsewhere() {
    let h = harness("second@example.com").await;
    h.state.insert_pending(
        "s1".into(),
        connect_pending_for("jane@example.com", "second@example.com"),
    );
    let first = set_cookie(&get(&h, "/connect?state=s1").await);
    let second = get(&h, "/connect?state=s1").await;
    assert_eq!(second.status(), StatusCode::OK);
    let second = set_cookie(&second);
    assert_ne!(first, second);
    // The newest browser is the one that may continue.
    let go = get_with_cookie(&h, "/connect/go?state=s1", &second).await;
    assert_eq!(go.status(), StatusCode::SEE_OTHER);
}

// ---------------------------------------------------------------------------
// Refresh-token rotation and reuse detection
// ---------------------------------------------------------------------------

fn refresh_jti(h: &Harness, token: &str) -> String {
    h.state.signer.verify_refresh(token).unwrap().jti
}

#[tokio::test]
async fn refresh_tokens_rotate_and_a_reused_one_revokes_that_clients_chain() {
    let h = harness("jane@example.com").await;
    let (client_id, _, r1) = sign_in_and_redeem(&h).await;
    // A second client of the same user (say, another AI app).
    let (other_client, _, other_refresh) = sign_in_and_redeem_as(&h, "other app").await;

    let (status, body) = refresh_grant(&h, &client_id, &r1).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let r2 = body["refresh_token"].as_str().unwrap().to_string();
    assert_ne!(refresh_jti(&h, &r1), refresh_jti(&h, &r2), "rotated");
    let (status, body) = refresh_grant(&h, &client_id, &r2).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let r3 = body["refresh_token"].as_str().unwrap().to_string();

    // r1 is two rotations old: someone else has a copy of it.
    let (status, body) = refresh_grant(&h, &client_id, &r1).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_grant");
    assert!(body.get("access_token").is_none());

    // That client's chain is gone, the legitimate token included...
    let (status, body) = refresh_grant(&h, &client_id, &r3).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], "invalid_grant");
    // ...but the user isn't signed out everywhere: the other client goes on.
    let rec = UserStore::new(h.secrets.clone())
        .load("jane@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rec.token_generation, 0);
    let (status, body) = refresh_grant(&h, &other_client, &other_refresh).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // A new sign-in works again.
    let (client_id, access, refresh) = sign_in_and_redeem(&h).await;
    assert_eq!(mcp_initialize(&h.app, Some(&access)).await, StatusCode::OK);
    let (status, body) = refresh_grant(&h, &client_id, &refresh).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn the_same_refresh_sent_twice_at_once_continues_one_chain() {
    let h = harness("jane@example.com").await;
    let (client_id, _, r1) = sign_in_and_redeem(&h).await;
    let (a, b) = tokio::join!(
        refresh_grant(&h, &client_id, &r1),
        refresh_grant(&h, &client_id, &r1)
    );
    assert_eq!(a.0, StatusCode::OK, "{}", a.1);
    assert_eq!(b.0, StatusCode::OK, "{}", b.1);
    let (ra, rb) = (
        a.1["refresh_token"].as_str().unwrap().to_string(),
        b.1["refresh_token"].as_str().unwrap().to_string(),
    );
    assert_eq!(
        refresh_jti(&h, &ra),
        refresh_jti(&h, &rb),
        "both answers carry the chain's current id"
    );
    // Whichever copy the client kept, its next refresh works.
    let (status, body) = refresh_grant(&h, &client_id, &rb).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rec = UserStore::new(h.secrets.clone())
        .load("jane@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rec.token_generation, 0, "nobody was signed out");
}

#[tokio::test]
async fn a_refresh_token_from_before_rotation_is_accepted_once() {
    let h = harness("jane@example.com").await;
    UserStore::new(h.secrets.clone())
        .save(&UserRecord::new("jane@example.com"))
        .await
        .unwrap();
    let client_id = register(&h.app).await;
    // No chain is stored for this client: as issued by the previous release.
    let old = h
        .state
        .signer
        .issue_refresh("jane@example.com", &client_id, 0)
        .unwrap();
    let (status, body) = refresh_grant(&h, &client_id, &old).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let new = body["refresh_token"].as_str().unwrap().to_string();

    // The chain has started: the new token rotates; the old one, presented
    // again after the grace window, is reuse.
    let mut rec = UserStore::new(h.secrets.clone())
        .load("jane@example.com")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rec.refresh_chains.len(), 1);
    rec.refresh_chains[0].rotated_at -= crate::users::REFRESH_GRACE;
    // Written raw: `save` would keep the newer stored chain.
    h.secrets
        .set(
            &crate::users::user_secret_name("jane@example.com"),
            &serde_json::to_string(&rec).unwrap(),
        )
        .await
        .unwrap();
    let (status, _) = refresh_grant(&h, &client_id, &old).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = refresh_grant(&h, &client_id, &new).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "signed out: {body}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_refresh_the_store_cannot_record_keeps_the_presented_token_current() {
    let (logs, _guard) = crate::test_support::LogCapture::start();
    let h = harness("jane@example.com").await;
    let (client_id, _, r1) = sign_in_and_redeem(&h).await;
    h.flaky
        .fail_writes_to(Some(crate::users::user_secret_name("jane@example.com")));
    let (status, body) = refresh_grant(&h, &client_id, &r1).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(body.get("refresh_token").is_none());
    h.flaky.fail_writes_to(None);
    let (status, body) = refresh_grant(&h, &client_id, &r1).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let logged = logs.text();
    assert!(logged.contains("saving refresh chain"), "{logged}");
    crate::test_support::assert_no_address("log", &logged);
}

#[tokio::test]
async fn mcp_and_discovery_answer_browsers_cross_origin_but_consent_pages_do_not() {
    let h = harness("jane@example.com").await;
    let send = |req: Request<Body>| {
        let app = h.app.clone();
        async move { app.oneshot(req).await.unwrap() }
    };
    // A browser's preflight for the MCP endpoint is answered, not challenged.
    let pre = send(
        Request::builder()
            .method("OPTIONS")
            .uri("/mcp")
            .header(header::ORIGIN, "https://claude.ai")
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(
                header::ACCESS_CONTROL_REQUEST_HEADERS,
                "authorization,content-type",
            )
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(pre.status().is_success(), "{}", pre.status());
    assert_eq!(pre.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    // The challenge itself is readable, WWW-Authenticate included.
    let challenge = send(
        Request::post("/mcp")
            .header(header::ORIGIN, "https://claude.ai")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(challenge.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        challenge.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "*"
    );
    let exposed = challenge.headers()[header::ACCESS_CONTROL_EXPOSE_HEADERS]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(exposed.contains("www-authenticate"), "{exposed}");
    let discovery = send(
        Request::get("/.well-known/oauth-protected-resource/mcp")
            .header(header::ORIGIN, "https://claude.ai")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        discovery.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "*"
    );
    // The pages a person walks through stay same-origin.
    let page = send(
        Request::get("/connect?state=x")
            .header(header::ORIGIN, "https://evil.example")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(
        page.headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );
}

/// One MCP request over HTTP, without a session.
async fn mcp_request(
    app: &Router,
    bearer: &str,
    version: &str,
    method: &str,
    mut params: serde_json::Value,
) -> (StatusCode, bool, serde_json::Value) {
    let mut req = Request::post("/mcp")
        .header(header::HOST, "localhost:8080")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .header("mcp-protocol-version", version);
    if version == "2026-07-28" {
        params["_meta"] = serde_json::json!({
            "io.modelcontextprotocol/protocolVersion": version,
            "io.modelcontextprotocol/clientInfo": {"name": "t", "version": "0"},
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        req = req.header("mcp-method", method);
        let name = params["name"].as_str().or(params["uri"].as_str());
        if let Some(name) = name
            && matches!(method, "tools/call" | "resources/read" | "skills/get")
        {
            req = req.header("mcp-name", name);
        }
    }
    let body = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    let resp = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let session = resp.headers().contains_key("mcp-session-id");
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).to_string();
    let json = text
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .chain([text.as_str()])
        .find_map(|l| serde_json::from_str(l.trim()).ok())
        .unwrap_or_default();
    (status, session, json)
}

#[tokio::test]
async fn every_protocol_version_works_without_a_session() {
    let h = harness("jane@example.com").await;
    let (_, access, _) = sign_in_and_redeem(&h).await;
    for version in ["2025-03-26", "2025-06-18", "2025-11-25", "2026-07-28"] {
        if version != "2026-07-28" {
            let params = serde_json::json!({
                "protocolVersion": version, "capabilities": {},
                "clientInfo": {"name": "t", "version": "0"}
            });
            let (status, session, v) =
                mcp_request(&h.app, &access, version, "initialize", params).await;
            assert_eq!(status, StatusCode::OK, "{version}");
            assert!(!session, "{version}: no session to lose on a deploy");
            assert_eq!(v["result"]["protocolVersion"], version);
        }
        let (status, _, v) = mcp_request(
            &h.app,
            &access,
            version,
            "tools/list",
            serde_json::json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{version}: {v}");
        assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 14);
        let call = serde_json::json!({"name": "settings", "arguments": {"intent": "test"}});
        let (status, _, v) = mcp_request(&h.app, &access, version, "tools/call", call).await;
        assert_eq!(status, StatusCode::OK, "{version}: {v}");
        let text = v["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("jane@example.com"), "{version}: {text}");
    }
}

#[tokio::test]
async fn skills_are_served_with_their_files() {
    let h = harness("jane@example.com").await;
    let (_, access, _) = sign_in_and_redeem(&h).await;
    let v = "2026-07-28";
    let none = || serde_json::json!({});
    let (_, _, d) = mcp_request(&h.app, &access, v, "server/discover", none()).await;
    let caps = &d["result"]["capabilities"];
    assert!(
        caps["extensions"]["io.modelcontextprotocol/skills"].is_object(),
        "{caps}"
    );
    let (_, _, l) = mcp_request(&h.app, &access, v, "skills/list", none()).await;
    let skills = l["result"]["skills"].as_array().unwrap();
    assert_eq!(skills.len(), 3, "{l}");
    let uri = skills[0]["uri"].as_str().unwrap();
    let params = serde_json::json!({ "uri": uri });
    let (_, _, g) = mcp_request(&h.app, &access, v, "skills/get", params.clone()).await;
    assert_eq!(g["result"]["skill"]["uri"], uri, "{g}");
    let (_, _, r) = mcp_request(&h.app, &access, v, "resources/read", params).await;
    let text = r["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("---\nname: pidge-inbox\n"), "{text}");
    assert_eq!(
        skills[0]["resources"][0]["size"].as_u64().unwrap() as usize,
        text.len()
    );
    let wrong = serde_json::json!({ "uri": "skill://pidge-inbox/../../etc/passwd" });
    let (_, _, e) = mcp_request(&h.app, &access, v, "resources/read", wrong).await;
    assert!(e["error"].is_object(), "{e}");
}
