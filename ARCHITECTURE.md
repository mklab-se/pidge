# pidge architecture

pidge is the e-mail and calendar client for AI agents. One engine does every mail and calendar
operation; three thin frontends put it in front of an agent:

| Frontend | Binary | Who uses it | Where it runs |
|---|---|---|---|
| CLI | `pidge mail …`, `pidge calendar …` | an agent with a shell (Claude Code, Codex), or a person | the user's computer |
| Local MCP server | `pidge mcp serve` (stdio) | an MCP client on the same computer | the user's computer |
| Hosted MCP server | `pidge-mcp` (HTTP) | Claude.ai, ChatGPT, Claude Code, Copilot and other remote MCP clients | Azure Container Apps (`pidge.mklab.se`) |

The design behind it is in [`docs/superpowers/specs/`](docs/superpowers/specs/); the user guide for the
hosted server is [`docs/mcp.md`](docs/mcp.md), its deployment [`deploy/azure/README.md`](deploy/azure/README.md).

## The crates

```mermaid
flowchart TB
  subgraph frontends["Frontends"]
    cli["pidge (CLI + stdio MCP)<br/>dynamic.rs, cli.rs, local.rs"]
    mcp["pidge-mcp (hosted MCP)<br/>OAuth server, bearer guard, engine.rs"]
  end
  engine["pidge-engine<br/>ops/ (14 operations), registry, queue, sync,<br/>classify, outbox, mcp.rs (shared MCP handler), cards, skills"]
  store["pidge-store<br/>SQLite index: handles, mail, events,<br/>queue + pending, docs, outbox, notes, bodies"]
  core["pidge-core<br/>types, Provider trait, HTML renderer, paths"]
  msclient["pidge-client<br/>Microsoft Graph provider, Microsoft OAuth,<br/>token backends, MCP connect client"]
  gmail["pidge-gmail<br/>Gmail + Google Calendar provider"]
  cli --> engine
  mcp --> engine
  engine --> store
  engine --> core
  msclient --> core
  gmail --> core
  cli --> msclient
  cli --> gmail
  mcp --> msclient
  mcp --> gmail
```

- **`pidge-core`** has no HTTP or auth: plain types and the `Provider` trait that every mail service
  implements.
- **`pidge-engine`** holds every operation once (`ops/`). The CLI commands, both MCP servers and the
  `SKILL.md` are generated from its registry, so behaviour, safety rules and wording are the same
  everywhere. It depends on traits only (`Provider`, `PrefsStore`, `Host`): it never knows whether it
  talks to Graph or Gmail, or runs on a laptop or in Azure.
- **`Host`** is the one seam where frontends differ: accounts and sign-in, attachment delivery
  (Downloads folder vs. signed link), document conversion, one-click unsubscribe, the outbox runner and
  where the activity log goes.
- **`pidge-client`** and **`pidge-gmail`** are the two providers. Every Graph call goes through
  `send_with_retry` (429/503/504 with `Retry-After`), uses immutable ids, and batches with `$batch`.

## How a call is answered

```mermaid
sequenceDiagram
  autonumber
  participant A as Agent (MCP client or shell)
  participant F as Frontend (CLI / stdio / HTTP)
  participant R as Engine registry
  participant O as Operation (ops/)
  participant I as Index (SQLite)
  participant Q as Queue (in process)
  participant P as Provider (Graph / Gmail)
  A->>F: tool call (with intent)
  F->>R: run_from(user, op, input, client, asking)
  R->>O: run
  O->>I: read (answers come from the index)
  O->>Q: submit change (index changes at once, pending row)
  O-->>R: answer with short ids (m12, g4, q7)
  R-->>F: answer, notes on top, activity line written
  F-->>A: text (+ card in _meta for clients that draw cards)
  Q->>P: carry out when due (0 to 60 s), retried
  P-->>Q: done, or a note for the next answer
```

- **Reads never call the mail service when they can avoid it.** The index is kept current by the
  *keeper* (a sync between calls: every minute while the user is active, every ten minutes otherwise)
  and by delta sync. A message body is fetched once and kept in the index for a week
  (`User::message`), with at most four requests to one mailbox at a time.
- **Changes are answered at once.** `queue::submit` changes the index and records a `pending` row that
  survives syncs; the provider is called when the instruction is due. `undo` drops what is still queued
  and sends the opposite of what is done. A failure restores the index and leaves a note for the next
  answer.
- **Background work** (sorting new mail, the user's AI, times in mail, parcels read ahead, standing
  rules) runs after the answer, never before it.
- **Sending** goes only through `mail_send` and the outbox: a risk check sets a 10 s / 30 s / 2 min
  hold or asks for the user's own yes. A sent draft is never sent again.
- **The user's own yes** comes in one of three ways: the agent asks in the chat, an MCP form
  (elicitation, for clients that show them), or a button in a card (MCP Apps).

## The hosted MCP server in Azure

Everything runs in one resource group (`pidge`, Sweden Central), defined in
[`deploy/azure/main.bicep`](deploy/azure/main.bicep) and deployed by the Release workflow on every
`v*` tag.

```mermaid
flowchart LR
  subgraph clients["MCP clients"]
    claude["Claude.ai / Claude Code"]
    chatgpt["ChatGPT"]
    copilot["Microsoft 365 Copilot<br/>(federated connector)"]
    cliclient["pidge CLI<br/>(pidge mcp connect)"]
  end

  subgraph external["Outside Azure"]
    dns["DNS: pidge.mklab.se<br/>CNAME + asuid TXT"]
    entra["Microsoft Entra ID<br/>login.microsoftonline.com/common<br/>app registration 'pidge' (public client, PKCE)"]
    graphapi["Microsoft Graph<br/>mail, calendar, mailbox settings"]
    google["Google OAuth + Gmail API<br/>+ Google Calendar API"]
    ai["AI through Ailloy: the server's<br/>(Decision-1.1 on Foundry, Jev as fallback)<br/>or the user's own key"]
    gh["GitHub Actions<br/>Release workflow"]
  end

  subgraph rg["Azure resource group: pidge"]
    subgraph cae["Container Apps environment cae-pidge (Consumption)"]
      app["Container App ca-pidge-mcp<br/>1 replica, 0.5 vCPU, 1 GiB<br/>pidge-mcp + pdftotext + markitdown + WeasyPrint<br/>index: /tmp/pidge-index (cache)"]
    end
    cert["Managed certificate<br/>pidge.mklab.se"]
    mi["Managed identity<br/>id-pidge-mcp"]
    kv["Key Vault kv-pidge-…<br/>signing key, user records,<br/>mailbox tokens, AI keys"]
    st["Storage account stpidge…<br/>blob: prefs/ (one JSON per user)<br/>blob: activity/ (append blob per user per day)"]
    acr["Container Registry crpidge…<br/>pidge-mcp images"]
    law["Log Analytics log-pidge<br/>container logs (no content)"]
    deployid["Managed identity<br/>id-pidge-deploy<br/>(GitHub OIDC)"]
  end

  claude -->|"HTTPS /mcp, bearer token"| app
  chatgpt -->|"HTTPS /mcp, bearer token"| app
  copilot -->|"HTTPS /mcp, bearer token"| app
  cliclient -->|"HTTPS /mcp, bearer token"| app
  dns -.-> app
  cert -.->|"TLS"| app

  app -->|"user sign-in (authorization code + PKCE)"| entra
  app -->|"refresh tokens, Graph calls"| graphapi
  app -->|"OAuth, Gmail and Calendar calls"| google
  app -->|"classification, times in mail (optional)"| ai

  app -.->|"runs as"| mi
  mi -->|"Key Vault Secrets Officer"| kv
  mi -->|"Storage Blob Data Contributor"| st
  mi -->|"AcrPull"| acr
  app -->|"stdout/stderr"| law

  gh -->|"OIDC federated credential"| deployid
  deployid -->|"Contributor on the resource group"| rg
  gh -->|"docker push"| acr
```

### What each part does

| Part | Role | Holds |
|---|---|---|
| **Container App `ca-pidge-mcp`** | The whole server: OAuth authorization server, consent and connect pages, `/mcp`, `/dl` signed downloads, `/ai` key page, `/healthz`. One replica (`maxReplicas: 1`): in-memory OAuth state, MCP tasks and the in-process queue must be in one place. `minReplicas: 1` keeps each user's index, held sends and undo warm. | The per-user SQLite index in `/tmp/pidge-index` (a cache: rebuilt from the mailbox after a restart), the in-process queue and timers, MCP tasks |
| **Managed identity `id-pidge-mcp`** | The only principal that can read the vault and the blobs, and pull images. No passwords or connection strings anywhere. | |
| **Key Vault** | RBAC-only secrets. | The token-signing key; one record per user (identity pinned to tenant and object id, token generation, refresh-token chain); one secret per mailbox (`mailbox-<address>-<hash8>`: refresh token, owner, provider); each user's AI key |
| **Storage account** | Azure Blob through the managed identity. | `prefs/`: one JSON per user (categories, rules, policy, timezone, VIPs, handle base). `activity/`: one append blob per user per day, one JSON line per call, job, AI use, question and server start, each with the pidge version. Kept indefinitely. |
| **Container Registry** | Images built by the Release workflow. | `pidge-mcp:<version>` |
| **Log Analytics** | Container logs. Nothing identifying: no addresses, subjects, bodies or token values; a user is an 8-character hash. | |
| **Managed certificate + DNS** | TLS for `pidge.mklab.se`. | |
| **Deploy identity `id-pidge-deploy`** | GitHub Actions signs in with OIDC (no stored Azure secret). Contributor on the resource group, and RBAC Administrator limited to the two roles the template assigns. | |

**There are no message queues, databases or functions in Azure.** The work queue, the outbox timer,
the keeper and MCP tasks run inside the one container; a normal shutdown finishes what was promised
(`User::finish`), a crash loses at most a minute of queued work. The SQLite index is a cache; what must
survive lives in Key Vault (identity, tokens) and Blob (preferences, what was read from receipts, activity log).

### Signing in: an MCP client connects

pidge is its own OAuth 2.1 authorization server. The user proves who they are at Microsoft, and the
same sign-in connects their mailbox.

```mermaid
sequenceDiagram
  autonumber
  participant C as MCP client (Claude, ChatGPT, Copilot)
  participant B as User's browser
  participant P as pidge-mcp
  participant E as Microsoft Entra ID
  participant K as Key Vault
  C->>P: GET /mcp (no token) → 401 + resource metadata (RFC 9728)
  C->>P: POST /register (RFC 7591): signed client id, redirect host on the allowlist
  C->>B: open /authorize (PKCE challenge)
  B->>P: /authorize: consent page names the client and where it goes
  B->>P: Continue (/authorize/go) sets a browser-binding cookie
  P->>B: redirect to login.microsoftonline.com/common (PKCE)
  B->>E: user signs in (personal or work account), consents to Graph mail scopes
  E->>B: redirect to /callback with code
  B->>P: /callback (cookie must match)
  P->>E: code → ID token + access + refresh token
  P->>P: account on the allowlist? pinned tenant + object id?
  P->>K: store user record and mailbox refresh token
  P->>B: redirect to the client with pidge's own code
  C->>P: POST /token (code + PKCE verifier) → pidge access token (1 h) + refresh token (30 d, rotating)
  C->>P: /mcp with Bearer token → tools
```

- Clients, codes and tokens are signed JWTs (HS256, key in Key Vault): no database of sessions.
- Refresh tokens rotate; a retired one presented again signs the user out everywhere.
- Redirects go only to known hosts (Claude, ChatGPT, Microsoft 365 Copilot, loopback) and only
  after the consent page.
- More mailboxes are added with `settings action=connect` (a signed `/connect` link; Gmail through
  `/callback/google`). Each mailbox secret names its owner, and the engine is given only the mailboxes
  that both the user record lists and that name the user (`engine::providers`): one user can never reach
  another's mail.

### One tool call on the server

```mermaid
flowchart LR
  req["POST /mcp<br/>Bearer token"] --> bearer["bearer.rs<br/>verify JWT, generation,<br/>AuthenticatedUser"]
  bearer --> handler["PidgeServer (engine/mcp.rs)<br/>protocol 2026-07-28 and older,<br/>no sessions"]
  handler --> source["engine::HttpSource<br/>this user's engine<br/>(created once, kept warm)"]
  source --> engine["engine op"]
  engine --> idx["SQLite index<br/>/tmp/pidge-index/<user>"]
  engine --> prov["Providers for this user's own mailboxes<br/>tokens from Key Vault"]
  engine --> prefs["prefs blob"]
  engine --> log["activity blob"]
  handler --> extras["form questions (elicitation),<br/>cards (MCP Apps),<br/>tasks, skills"]
```

What the protocol adds on top of plain tools, per client (each request says what its client can do):

- **Form questions** (elicitation, multi round-trip requests): pidge itself asks the user before
  sensitive mail or a calendar change that e-mails others. The agent cannot answer for them.
- **Cards** (MCP Apps, `ui://pidge/card`): the inbox deck with buttons, a draft with Send, a question
  with Yes/No. The server builds the card from the answer; buttons call `pidge_card` (visible to the
  card only) with a single-use token; what was pressed is told to the agent in its next answer.
- **Tasks**: searching the whole mailbox and reading attachments run as tasks for clients that wait
  for them, kept to their own user.
- **Skills**: `pidge-inbox`, `pidge-mail`, `pidge-calendar` as `SKILL.md` resources.

## The CLI and the local MCP server

```mermaid
flowchart LR
  agent["Agent with a shell<br/>or a person"] --> cli["pidge mail/calendar/settings …"]
  mcpc["Local MCP client"] --> stdio["pidge mcp serve (stdio)"]
  cli --> engine["Engine (same ops)"]
  stdio --> engine
  engine --> idx["~/.cache/pidge/index.db"]
  engine --> prefs["~/.config/pidge/prefs.json"]
  engine --> cfg["~/.config/pidge/config.yaml<br/>(mailboxes, storage choice)"]
  engine --> keychain["OS keychain<br/>(refresh tokens)"]
  engine --> outbox["detached 'pidge outbox run'<br/>sends held mail after the CLI exits"]
  engine --> entra2["Microsoft Entra ID (PKCE in the browser)"]
  engine --> graph2["Microsoft Graph"]
  engine --> google2["Google APIs"]
  cli -.->|"pidge mcp connect"| hosted["Hosted pidge-mcp<br/>(moves mailboxes there)"]
```

- Files live where `pidge_core::paths` says: XDG layout on macOS and Linux, `%APPDATA%` on Windows.
- Tokens are in the OS keychain by default; a file store (mode 0600) is opt-in for development.
- On the CLI the queue runs inline (a change is done when the command returns) and the outbox hands
  held mail to a detached `pidge outbox run` process.
- `pidge skill` prints a `SKILL.md` for agents; `pidge mcp connect/status/logout` sign the CLI into a
  hosted server.

## Releases

One `v*` tag ships everything from [`.github/workflows/release.yml`](.github/workflows/release.yml):
CI; auditable binaries with CycloneDX SBOMs for Linux, macOS (Intel, ARM) and Windows; the GitHub
Release; the Homebrew tap; crates.io (`pidge-core` → `pidge-client` → `pidge-gmail` → `pidge-store` →
`pidge-engine` → `pidge`); the MCP image to the registry; and the deploy to Azure, which ends with a
smoke test of `/healthz`. pidge is built with the latest stable Rust.
