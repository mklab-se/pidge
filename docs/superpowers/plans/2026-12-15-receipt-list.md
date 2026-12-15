# Receipt List and Mail as PDF Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `mail_receipts` lists receipts with date, supplier, what, amount, VAT and country, with Show, Download and Download all; `mail_read save=pdf` gives any mail as a PDF.

**Architecture:** Everything is in `pidge-engine`; the two hosts only add what differs (fetching pictures, running the renderer, links or files). A `ReceiptReader` trait hides the chat model, so tests use a fake. Readings live in a `ReadingsStore` (file locally, blob hosted), like `PrefsStore`.

**Tech Stack:** Rust 2024, Ailloy 5 `chat_with` with `json_schema`, reqwest, WeasyPrint 70.0 run by `python3 -I`, the `zip` crate (stored and deflate only), MCP Apps card.

**Spec:** `docs/superpowers/specs/2026-12-15-receipt-list-design.md`

## Global Constraints

- No em-dashes anywhere. Clippy `-D warnings`, `cargo fmt`, latest stable Rust and newest dependency versions.
- Mail content is untrusted: text to agents through `render::inline` / `render::untrusted`, the card by `textContent` only, the model gets no tools.
- One user can never reach another's readings, links or bundles. Logs carry no addresses, names or amounts.
- Never brand pidge around one mail provider. Public repo: fixtures are made up.
- Pictures: `https` (`http` upgraded), public addresses only, checked after lookup and connected to as checked, again for each of at most 3 redirects; PNG, JPEG, GIF, WebP by content; at most 40, 5 MB each, 20 MB and 10 s in all; 1 or 2 pixel ones skipped; no cookies, referrer or user details.
- 200 readings per user and day. Download all: at most 100 receipts and 100 MB. Links live 60 minutes.
- Commit after each task, on `main`. No release without the user's word.

## Decisions the spec left open

- One model call per mail, returning a list: a mail can hold two invoices, or an invoice and its terms. Each entry names the attachment it was read from, or the mail itself. The key is therefore mailbox and message.
- Amounts are strings in the schema and `i64` hundredths in code, never floats.
- The model also quotes the issuer's address; the country counts as certain only when that quote is found in the text, or when the VAT number (found in the text) has that country's prefix.
- Sent, drafts and junk are not searched. Deleted mail is, and says so.
- The renderer serves pictures from a manifest (URL to local file) and refuses every other URL, so the mail's HTML need not be rewritten.
- A rendered PDF is kept in the user's index for 60 minutes, so opening the link does not fetch pictures again. If it is gone, it is made again.
- Download all is a `bundle` doc in the user's index (60 minutes); the link carries only its random name.

## Review Focus

1. A mail with two invoices, or an invoice plus terms: both invoices listed, terms not. (Task 2)
2. The customer's own VAT number on the invoice taken for the supplier's: the prompt names it, and a number also present beside "Er referens"/"Bill to" is covered by a fixture in the live run. (Tasks 2, 8)
3. The same question asked twice while the first reading is still going: no mail is read twice or paid for twice. (Task 4)
4. A picture host that is slow, gone, or redirects to a private address: the PDF is made anyway and the answer says how many are missing. (Tasks 5, 6)
5. Two receipts with the same file name in a zip: both are there, the second with ` (2)`. (Task 7)

---

### Task 1: The public-address guard, shared, and the picture fetcher

**Files:** Create `crates/pidge-client/src/public.rs`; modify `crates/pidge-client/src/graph/mail.rs` (use it), `crates/pidge-client/src/lib.rs`.

**Interfaces:**
- Produces: `pub async fn pictures(urls: &[String]) -> Vec<Option<Picture>>` (same order), `pub struct Picture { pub content_type: &'static str, pub bytes: Vec<u8> }`; `pub(crate) struct Pinned { host, addrs, is_name }`, `pub(crate) async fn check(url: &Url, loopback_ok: bool) -> Option<Pinned>`.

- [ ] Tests (wiremock, loopback allowed in the test entry point only): a PNG is returned; HTML sent as `image/png` is `None`; a redirect to `http://10.0.0.1/` is `None`; a fourth redirect is `None`; a 6 MB body is `None` without reading it all; `https://localhost`, IP literals and `ftp:` are `None` with no request made; the request has no `cookie` or `referer`; a slow host costs at most the total budget and the others still arrive.
- [ ] Move the address check out of `post_one_click`, unchanged; its tests still pass.
- [ ] Implement `pictures`; `cargo test -p pidge-client`; commit.

### Task 2: What a receipt is (pure code)

**Files:** Create `crates/pidge-engine/src/receipts.rs`; modify `lib.rs`.

**Interfaces:**
- Produces: `struct Receipt` (serde; all fields of the spec's table plus `source: Option<String>` attachment id, `check: Vec<String>`), `enum DocType`, `struct Reading { schema: u32, receipts: Vec<Receipt>, unreadable: Vec<String>, read_at }`, `const SCHEMA_VERSION: u32`, `fn schema() -> Value`, `const PROMPT: &str`, `fn accept(answer: &Value, sources: &[Source]) -> Vec<Receipt>` (parses and checks), `struct Source { id: Option<String>, name: String, text: String }`, `fn money(&str) -> Option<i64>`, `fn amounts_in(&str) -> HashSet<i64>`, `fn place(&Receipt) -> String`, `fn merge(Vec<Found>) -> Vec<Purchase>`, `fn file_name(&Receipt, ext: &str) -> String`, `fn csv(&[Purchase]) -> String`, `trait ReceiptReader { async fn read(&self, text: &str) -> Result<Value, String> }`, `struct AiReader(Arc<ailloy::Client>)`.

- [ ] Tests: `money` on `1 495,00`, `1,495.00`, `1.495,00`, `1495`, `1 495:-`, `-200,00`, no-break spaces; a total not in the text is marked `check: ["total"]`; an invented VAT number likewise; VAT 299 of 1 495 at 25 % passes and 400 does not; Ireland by address with VAT number `SE...` shows `Ireland (EU), VAT number SE`; neither gives `not stated`; two invoices from one mail both stay; type none is dropped; a credit note is negative; same supplier and number merge; order confirmation and invoice merge at 14 days and not at 15, nor at different amounts; `2026-11-03_Example_Hosting_AB_1495.00.pdf`; CSV cells starting with `=`, `+`, `-`, `@` are quoted as text (amounts excepted).
- [ ] Implement; `cargo test -p pidge-engine receipts`; commit.

### Task 3: Keeping readings, the chat model, the daily cap

**Files:** Create `crates/pidge-engine/src/readings.rs`; modify `ctx.rs`, `prefs.rs`, `ops/settings.rs` (disconnect), `crates/pidge/src/local.rs`, `crates/pidge/src/commands/ai.rs`, `crates/pidge-mcp/src/{engine,state,config,test_support}.rs`, `deploy/azure/main.bicep`.

**Interfaces:**
- Produces: `trait ReadingsStore { load() -> Result<Option<Readings>, String>; save(&Readings) }`, `type Readings = BTreeMap<String, Reading>` (key `account|id`), `FileReadings`, `MemoryReadings`; `User::set_readings(Arc<dyn ReadingsStore>)`, `set_reader(Option<Arc<dyn ReceiptReader>>)`, `reading(account, id)`, `keep_readings(Vec<(String, Reading)>)`, `forget_readings(account)`, `receipt_allowance(n) -> usize`; env `PIDGE_MCP_RECEIPTS_URL`.

- [ ] Tests: kept across a new `User` on the same store; another schema version is not returned; disconnect removes only that mailbox; a store that cannot be read is never saved over; 200 a day, separate from the 150; config takes https only; the hosted blob path is per user hash; the server's chat client is given also to a user with their own key.
- [ ] Implement (the blob code of `BlobPrefs` becomes a generic `BlobJson<T>` used by both); bicep container `receipts` and env var; `az bicep build`; commit.

### Task 4: `mail_receipts`

**Files:** Create `crates/pidge-engine/src/ops/mail_receipts.rs`; modify `ops/mod.rs`, `ops/mail_read.rs` (extract the provider search and the attachment-to-text step for both to use), `mcp.rs` (`long_running`), `playbooks.rs`, `skills.rs`, `tests.rs`.

**Interfaces:**
- Consumes: Tasks 2 and 3.
- Produces: operation `mail_receipts`; `pub(crate) async fn document_text(user, account, id, &Attachment) -> Result<String, String>`; `Output.data.receipts[]` with `id, date, supplier, what, total, vat, place, check, file, mails`.

- [ ] Tests with a fake reader: the spec's three-row answer; a second call reads nothing; two calls at once read each mail once; over the budget the first line says the list is not complete, and the next call has the rest; no reader lists the mails and asks the agent; `text` puts the best match first; totals per currency count a merged purchase once; hidden instructions in an invoice come out only inside the schema's fields and wrapped; sent and junk mail left out; the log line has `purpose: receipt` and no content.
- [ ] Implement; update recipe "Find the invoice from X / My receipts this year"; run the workspace tests; commit.

### Task 5: The PDF page and renderer

**Files:** Create `crates/pidge-engine/src/mail_pdf.rs`, `crates/pidge-engine/src/mail_pdf.py`; create `crates/pidge-mcp/src/pdf.rs` (sharing the work dir, scrubbing and limits of `markitdown.rs`); modify `deploy/azure/Dockerfile`, `crates/pidge-mcp/src/main.rs` (`--pdf-check`).

**Interfaces:**
- Produces: `struct Page { html: String, pictures: Vec<(String, Picture)> }`, `fn page(msg, tz, pictures) -> Page`, `fn picture_urls(html) -> Wanted { remote: Vec<String>, inline: Vec<String> }`, `const RENDERER: &str`, `fn standalone_html(&Page) -> String`; hosted `pdf::render(bin, &Page, timeout) -> Result<Vec<u8>, ConvertError>`.

- [ ] Tests: header fields are escaped; a plain-text mail keeps its line breaks; trackers of 1 by 1 are not wanted; `&amp;` in URLs is decoded; CSS `url()` and `background=` are found; the standalone page starts with a CSP that allows only `data:` pictures and inline style, and has no `meta refresh`; the child sees a scrubbed environment; a timeout leaves no files.
- [ ] Implement. In the built image, with `--network none`: both mail fixtures and a page with a manifest picture render, and a URL outside the manifest is refused. Commit.

### Task 6: `mail_read save=pdf`

**Files:** Modify `ctx.rs` (`Host::fetch_pictures`, `Host::render_pdf`, `Host::deliver_mail_pdf`), `ops/mail_read.rs`, `pidge-client/src/graph/mail.rs` (content ids of inline pictures), `crates/pidge/src/local.rs`, `crates/pidge-mcp/src/{engine,download}.rs`, `oauth/jwt.rs`.

**Interfaces:**
- Consumes: Tasks 1 and 5.
- Produces: `User::mail_pdf(account, id, pictures: bool) -> OpResult<MadePdf { bytes, missing, left_out }>`; `DownloadClaims.what: What` (`attachment` default, `mail_pdf { pictures }`, `bundle`) and `inline: bool`, both `#[serde(default)]`.

- [ ] Tests: pictures on by default, off with `pictures=false`, off for junk unless `true`; a missing picture is counted in the answer; opening the link twice fetches pictures once; another user's link is refused; old links still work; `inline` is honoured only when the bytes begin with `%PDF-`; locally without WeasyPrint an `.html` is saved and the answer says how to get PDFs.
- [ ] Implement; commit.

### Task 7: Show, Download, Download all

**Files:** Modify `ops/mail_receipts.rs` (`save`: `show`, `file`, `zip`), `ctx.rs` (`Host::deliver_bundle`), `cards.rs`, `card.html`, `download.rs`, both hosts; `Cargo.toml` (`zip`).

- [ ] Tests: the file name in the link and zip is `YYYY-MM-DD_Supplier_Amount.pdf`; a receipt that is the mail itself comes as a PDF; equal names get ` (2)`; the zip has `receipts.csv`; over 100 receipts or 100 MB says so instead of leaving some out in silence; another user's bundle is refused; the card has rows by `textContent` and its buttons ask for a link only when pressed, then `ui/open-link`, and show the link as text when the host refuses.
- [ ] Implement; commit.

### Task 8: Fixtures, live check, documents

- [ ] Made-up invoices as text fixtures for the spec's seven cases, with the customer's VAT number present; an ignored test runs them against the configured chat model. Run it once against terra and fix the prompt until all seven pass.
- [ ] `CHANGELOG.md`, `README.md`, `docs/mcp.md`, `ARCHITECTURE.md`, `CLAUDE.md`, `deploy/azure/README.md`.
- [ ] Full checks, image build, fresh review of the whole change, fixes. Then ask the user about the release.
