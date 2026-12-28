# Changelog

All notable changes to this project will be documented in this file.

## [3.12.0] - 2026-12-28

From two weeks of the activity log (527 calls, one error).

### Changed

- **PDF attachments are read in a fraction of a second.** A PDF's text now comes from `pdftotext`
  (poppler): 0.01 to 0.2 s for the invoices tried, where markitdown took 3 to 12 s and was almost
  half of all the waiting in the log. markitdown still reads everything else, and a PDF `pdftotext`
  finds no text in. On the server it runs inside the same fence as markitdown; on your own
  computer pidge uses `pdftotext` when it is installed (`brew install poppler`), and it is enough
  on its own for PDFs.
- **A calendar plan waits three days, not fifteen minutes**, and asking for the same change again
  gives the same plan back. The log had a title change asked for one day and agreed to the next,
  when its plan was long gone.
- **The instructions put first what an agent cannot do without.** Some programs keep only the first
  2,000 characters of a server's instructions; the receipt list, parcels and sending came after
  that. A test now keeps them before it.
- `mail_find` for invoices or receipts points to `mail_receipts`, which nobody had called.

### Added

- `calendar_act action=update notify=false` changes an event without e-mailing its attendees, and
  so without a plan, where the calendar can do that (Google's). A Microsoft calendar always tells
  them: there the plan says so.

### Fixed

- The same attachment asked for twice at once was converted twice. The second call now waits for
  the first one's text.
- `mail_act` with ids and their mailbox named was refused ("give ids or selector fields, not
  both"). The mailbox is ignored: the ids say where they are.

## [3.11.0] - 2026-12-15

### Added

- **Receipts and invoices as a list** (`mail_receipts`, `pidge mail receipts`). For bookkeeping: "my
  receipts for November" gives date, supplier, what was bought, amount, VAT and the supplier's
  country, read from the mails and their attachments, with totals per currency. For a return:
  `text="running shoes"` finds the one, with order number, payment and last day for returns. An
  invoice, its order confirmation and its reminder are one purchase. Dates, amounts, currency, VAT
  and numbers are looked up in the document they came from, and the country counts only when the
  document bears it out; what does not hold is marked `check`. An invoice belongs to the month it
  is dated, whenever its mail came. Photos and scans are not read, and the answer names every mail
  with something in it that was not. It needs a chat model: the server's, or the one in your own Ailloy config. Without one
  the agent gets the mails and reads them itself.
- **Receipts as files, ready to file.** `save=zip` (and the card's "Download all") gives all of them
  in one file, named `2026-11-03_Supplier_1495.00.pdf`, with the list as `receipts.csv`.
- **A mail as a PDF** (`mail_read save=pdf`): sender, date and subject on top and its own layout
  below, with the pictures it shows. Pictures on the internet are fetched by pidge itself, only from
  public addresses and without trackers; `pictures=false` leaves them out, and mail in the junk
  folder gets none unless asked. On your own computer it needs WeasyPrint; without it you get a
  self-contained web page.
- A card with the receipts, where the app draws pidge's cards: Show, Download and Download all.

### Fixed

- A mail whose attachments could not be listed for a moment was kept as a mail without any. It is
  asked for again, and `mail_read` says so.
- An id (`m12`) for an old mail found by a search stopped working at the next sync. It now lasts
  a day.
- A search at Microsoft 365 that asks for more than 100 mails gets them.

## [3.10.1] - 2026-12-15

### Fixed

- The release itself: 3.10.0 reached crates.io and the hosted server but has no downloads and no
  Homebrew update, because GitHub's Windows build machines lacked `unzip`. Pidge is the same.

## [3.10.0] - 2026-12-15

### Added

- **The hosted server has its own AI.** Every user without a key of their own gets mail sorted
  and sends checked by the server's AI: an Ailloy config in `PIDGE_MCP_AI_CONFIG`, on
  pidge.mklab.se Microsoft-Decision on Foundry through the server's managed identity (no key), with
  TypeSafe Jev as fallback. A user's own key on `/ai` still comes first.

### Changed

- Ailloy 5.0 (managed identity for Azure nodes).
- When an app draws pidge's card, the agent is told not to repeat what the card shows and not to
  ask what its buttons ask. In ChatGPT a draft appeared twice (the card and the agent's text) with
  "not sent yet, shall I send it?" next to a Send button that had just sent it.

### Fixed

- **Searches for many things at once are fast again.** `A OR B OR C OR D` sent more requests to a
  mailbox at once than Microsoft allows, so all of them waited: half of these searches took 4 to
  10 s, and some answered before they were done. Searches now take turns with the mailbox's other
  requests, three at a time.
- Mail from another year shows its year ("27 Jan 2025"). Without it an agent took an old invoice
  for one of this year, and searched for it in the wrong year.
- Parcels: a shop's "on its way" and its later "ready to collect", and a shop's "sent with Early
  Bird" and Early Bird's "delivered", are one parcel when no other fits. Theatre, concert and
  museum orders are not parcels.

## [3.9.1] - 2026-12-07

### Changed

- The activity log records when an app fetches the card view, so it shows whether cards are
  actually drawn and not only offered.

## [3.9.0] - 2026-12-07

### Changed

- **Ailloy 4.0.** Sorting mail and checking sends use a decision model (TypeSafe Jev or
  Microsoft-Decision on Microsoft Foundry); chat models no longer answer these questions. Locally,
  the fallback nodes set in Ailloy (`fallbacks.eval`) are tried in order when the first is out of
  credits, refuses the key or is down. The hosted `/ai` page offers TypeSafe only; a saved OpenAI
  or Anthropic key shows as failing and needs replacing.
- `pidge ai test` asks the eval model pidge uses whether a text is a receipt and says which node
  answered, instead of sending a chat message to the chat model.

## [3.8.0] - 2026-12-07

### Fixed

- **Receipts and invoices are found in old mail too.** `mail_find kind=receipt` (and any `kind=` or
  `category=`) only looked in pidge's index of recent mail, and ignored `everywhere=true`: a bill
  from last year was not found however the agent asked. Now the mail service is searched for the
  sender, the words or (receipts alone) receipt words, and what it finds is sorted before it
  counts. Below the receipts the answer lists what the same search found that pidge sorted
  otherwise, so a bill taken for a notice is there without a second search.
- More bills are recognised: renewals ("har förnyats", "has been renewed"), payment notices
  (betalningsavi, inbetalningskort, autogiro, premieavi, "din betalning", "your payment"), and a
  machine sending a file whose text says invoice or kvitto. Mail already in the index is sorted
  again (what rules, the user's AI and the agent decided stays).
- Parcels: an order with no news for 10 days, or a parcel whose expected day is two days past
  without news, is under "most likely here" instead of "on its way". Restaurant orders, tickets
  and bookings are no longer parcels.

### Changed

- **Attachments are converted once.** A PDF or document read once is kept as text for 30 days:
  reading it again is instant instead of 5 to 30 seconds.
- Hosted: the server has twice the processor and memory (0.5 vCPU, 1 GiB), conversions may take 45 s
  (was 30 s), and download links are valid 60 minutes (was 15).
- `mail_find everywhere=true` waits up to 12 s for the mail service (was 4 s), so one call is enough.
- A `mail_find` for everything since a time says that `overview` answers it in one call, with what
  waits for the user. The instructions have a recipe for finding receipts and invoices.

## [3.7.0] - 2026-12-07

### Changed

- **Outgoing mail looks like mail.** What an agent writes is laid out as a clean e-mail: paragraphs
  with space between them, real lists from `- ` and `1. ` lines, `**bold**`, links, in the font
  Outlook writes with, every style inline. Before, a reply from a Microsoft mailbox lost the space
  between its paragraphs (Outlook's reply style sheet takes it away) and lists were lines with
  dashes. New mail from Microsoft mailboxes is HTML too, and Gmail mail gets an HTML part next to
  the text part, with the quoted message as a quote. The words are never changed.
- **Sending waits seconds, not minutes.** The hold that lets the user stop a mail is 5 s for a short
  reply to someone they know, 8 s normally and 15 s for a first mail to an address, a forward or
  files (was 10 s, 30 s and 2 min). Mail that needs the user's own yes still waits for it.

### Added

- A draft whose text is one block, or has a paragraph that goes on and on, says so in the answer,
  so the agent can lay it out before the user approves it.
- The instructions and skills say how to lay out a mail: greeting, short paragraphs, `- ` lists for
  several points, no headings or emoji unless the user writes so.

## [3.6.0] - 2026-12-04

### Added

- **Drafts carry files from other mail.** `mail_draft attach=["m12"]` puts the files of m12 on the
  draft (`"m12: avtal"` only those whose name has the word), on Microsoft 365, Outlook.com and
  Gmail, up to 25 MB; large files go to Microsoft through an upload session. A revised draft keeps
  its files, and the preview lists them. Seen in the log: an agent had read a signed agreement with
  pidge but could not attach it to the mail the user approved, and asked the user to sign in to
  their mail in a browser instead.
- The instructions say that pidge does all of the mail itself: never the mail service in a browser.

## [3.5.1] - 2026-12-04

### Fixed

- ChatGPT no longer warns "These private tools can't render their widgets: pidge_card": the tool
  behind the card buttons is only callable from a card and has no card of its own.

## [3.5.0] - 2026-12-04

### Added

- **`overview`: where things stand, in one read-only call.** Mail waiting for the user's answer and
  unanswered invitations; the user's own mail nobody has answered; what is coming up (calendar and
  times in mail, with clashes); parcels and orders; flagged mail. Made for morning briefs and for
  agents that look in on their own (Dots in ChatGPT, Claude Duet, scheduled tasks), which built the
  same picture from 12 to 25 calls. It marks nothing seen.
- The instructions tell an agent looking in on its own to use reads only and leave the user's "new"
  alone.

## [3.4.0] - 2026-12-04

What the activity log of the first days with cards, and with a second user, showed.

### Fixed

- **A draft is never sent twice.** An agent that missed a send (pressed in a card) could send the same
  draft again, and it went out a second time. Now the second send answers that it was already sent.

### Added

- **The agent hears what was pressed in a card:** its next answer starts with what the user did
  there, so it does not do it again.
- **Parcels:** orders a shop has confirmed but not sent are listed ("ordered, not sent yet");
  "collected" means the user has the parcel, and closes the earlier "ready for collection"; parcels
  without news for 14 days are listed apart as most likely here; tracking links lose their tracking
  of the reader.
- `calendar_act action=create events=[...]` creates several events in one call.
- `account` takes part of an address ("gmail", "terrasense") when only one mailbox has it, and an
  unknown one is answered with the user's mailboxes.
- `ARCHITECTURE.md`: the crates, how a call is answered, the Azure services and how they connect,
  sign-in, the CLI.
- Dependencies updated to their latest versions.

### Changed

- While a mailbox is still loading for the first time, `mail_find` also asks the mail service, so
  "my latest mail" is not empty in the first minutes.

## [3.3.0] - 2026-12-01

pidge now builds with the latest stable Rust, and its dependencies are on their newest versions.

### Changed

- **Rust 1.100 or newer** to build from source (`rustup update stable`). The minimum follows the
  latest stable Rust from now on.
- `mail-parser` 1.x reads Gmail messages (was held on 0.11 for older Rust).
- `rusqlite` 0.43 for the local index, `jsonwebtoken` 12 for the hosted server's tokens.
- The release workflow's tool installer is on its latest pinned version.

## [3.2.1] - 2026-12-01

### Added

- **Microsoft 365 Copilot can sign in:** its redirect hosts (`teams.microsoft.com` for declarative
  agents, `global.consent.azure-apim.net` for Copilot Studio) are allowed by default. `docs/mcp.md`
  says how to connect.

## [3.2.0] - 2026-12-01

What the activity log of the first week of 3.x showed, and cards and tasks from MCP 2026-07-28.
Refresh the pidge connection in each client to get the cards.

### Added

- **Cards (MCP Apps):** in clients that draw them, the inbox deck comes with buttons per group
  (archive, delete, mark read, next), a draft with a Send button, and a question with Yes and No.
  A press is the user's own answer; the text answer stays complete for every other client.
- **Tasks:** searching the whole mailbox and reading attachments run as MCP tasks in clients that
  support them, without the 4 second limit.
- **Parcels in one call:** `mail_find kind=delivery` reads the delivery mails itself and tells each
  parcel's carrier, tracking number, expected time and tracking link. Mails from the shop and the
  carrier about one parcel are one parcel. New delivery mail is read ahead in the background.
- The log says when a client reads a skill, and how a question was answered (form or card).

### Changed

- **A message is read from the mail service once,** then kept in the index for a week, and at most
  four requests go to one mailbox at a time. Reading ten messages took 9 to 10 seconds.
- A search of the whole mailbox that runs out of time goes on in the background: the same call a
  minute later has the rest.
- "Sent ..." is told at the top of the next answer only within half an hour; failures still wait.
- `mail_act next=true` alone deals the next deck.

### Fixed

- Mail that cannot be answered (a closed case, "do not reply") no longer asks for a reply.
- Mail the user has answered since (in the conversation, or to the sender) no longer waits for an
  answer.

## [3.1.0] - 2026-11-25

More of the MCP specification 2026-07-28. Clients that do not know the new parts work as before.

### Added

- **pidge asks you itself** before sensitive mail goes out and before a calendar change e-mails other
  people, in clients that can show a form (multi round-trip requests, elicitation). The question shows
  the mail, and an agent's `approve` or `plan=` is not your yes there.
- **Skills over MCP:** `pidge-inbox`, `pidge-mail` and `pidge-calendar`, loaded when they are needed.
- The activity log names each client's protocol version and what it can do, and logs questions put to
  the user with their answer.

### Changed

- **No sessions for older protocol versions either:** a deploy no longer makes a client reconnect.
- `pidge mcp connect` and `status` speak 2026-07-28 where the server does, else the older handshake.

## [3.0.2] - 2026-11-24

What a second independent review found, mostly in the calendar (several older than 3.0).

### Fixed

- A second change to an event within half a minute undid the first.
- Undoing a delete the calendar had refused made a second event; an undo that could take back only
  part said it took back all.
- Policy `notify=deny` now holds for answers and for `clear`; an agent cannot switch the plan before
  e-mailing others off (`notify=allow` is for the user, in `prefs.json`).
- Deleting a meeting others are invited to tells them, so it is a cancellation with a plan first.
  Replacing the attendees names those who are taken off.
- `mail_send action=approve` sends only a mail the user was asked about, unchanged since.
- Whole-day events keep their days when changed, moved or restored, at Microsoft and Google.
- A whole series keeps its time of day through daylight saving, and gets a new time without moving
  its days. `scope=series` works for answers.
- Creating an event is safe to repeat after a lost answer; `.ics` files with Windows time zones or a
  `DURATION` are read right.
- Parcels that could not be delivered, will be, or are at a pickup point are not "delivered".
- Dates: "next week", other time zones, several days, dotted dates, and amounts or lengths that look
  like times.

## [3.0.1] - 2026-11-24

### Fixed

- `pidge-engine` builds on its own, so 3.0 reaches crates.io (3.0.0 was published as binaries,
  Homebrew formula and hosted server, but not as a crate).

## [3.0.0] - 2026-11-24

Fast and natural, from what the activity log showed: few calls, instant answers, one deck at a time.
Design: `docs/superpowers/specs/2026-11-24-pidge-3-fast-and-natural-design.md`. Tool and command
names change (reconnect or refresh pidge in your client); mailboxes, tokens and settings carry over.

### Added

- **`mail_inbox`** (was `mail_brief` and `mail_triage`): the inbox in groups with a suggestion each, a
  deck at a time, to be talked through without further calls. Groups (`g4`) stand for their messages.
- **One `mail_act` settles a deck:** `actions=[...]`, groups as ids, `next=true` for the next deck.
- **`undo`** for mail, calendar and mail on its way, whether or not it has been carried out, with
  `instead=` to do something else.
- **"Always do that":** `always=sender` or `kind` makes a standing rule for mail that comes later.
- **Happenings:** mail about something that happens at a time says when, and whether that is free,
  clashes or is already booked; `calendar_act action=create from_message=m12` adds it.
- **Parcels:** kind `delivery`; `mail_find kind=delivery` says where each parcel is.
- `mail_find` takes alternatives (`OR`, commas) and `everywhere`; `mail_read` takes several ids and
  cuts long tracking links to where they lead.
- The activity log names the pidge version on every line, marks server starts, and logs what the
  queue carried out and what the AI was asked.

### Changed

- **Every change is queued with an id (`q7`)** and answered at once; retried if the service hiccups,
  in order per message, finished on shutdown. A message that was already gone counts as done.
- **Plans only** for descriptions that match more than 50 messages (`ask_over`) and for calendar
  changes that e-mail others. Messages the user named are never asked about again.
- **Reads answer from the index**, which keeps itself current in the background and shows changes
  still on their way. Sorting, the AI and sender lookups never hold up an answer.
- 12 tools instead of 16: `calendar_act` (was `calendar_event`, `calendar_act`, `calendar_respond`),
  `settings` (was `accounts`, `mail_setup`), `intent` is now a field on every tool. `mail_act
  categorize` is the one way to categorize, and teaches pidge (`classify` is gone).
- Replies are checked for sensitive content on the user's own text, not the quoted history.

### Fixed

- Duplicates and phantom messages from the mail service's search: a hit is matched by Message-ID,
  and stale hits are left out.
- A handle from before a restart could mean another message; now it is unknown.
- A message that moved between folders lost what pidge knew about it.
- Case-insensitive search for words with å, ä, ö.

## [2.1.2] - 2026-11-22

### Fixed

- **Hosted:** calls that arrived together for a user the server had not set up yet (right after a
  restart, an agent searching in parallel) each set the user up with their own connection to the
  same index, and one could fail with `index: database is locked`. They now wait for one setup.

## [2.1.1] - 2026-11-22

### Added

- **Intent log:** each line also names the MCP client that made the call, as it introduced itself
  when connecting (`"client": {"name": "...", "version": "..."}`; `null` from the CLI). Tools and
  their inputs are unchanged.

## [2.1.0] - 2026-11-22

### Added

- **Intent log:** agents start each request with the new `intent` tool (`pidge intent "..."`): a
  sentence or two on what the user asked, returning an id that every other tool takes as `intent`.
  Every call is logged with its intent, input, duration, outcome and answer (capped at 4,000
  characters), one JSON line each: `~/.cache/pidge/activity/` locally, the `activity` Blob container
  hosted (`PIDGE_MCP_ACTIVITY_URL`). Nothing is deleted.

### Changed

- Dependencies updated (Ailloy 3.3, Rust 1.100 toolchain); unused dependencies left over from 1.x
  removed (the terminal UI and image crates, `linkify`, and a few per-crate leftovers).

## [2.0.0] - 2026-11-06

pidge 2.0: a ground-up rebuild around one engine. Design and reasoning:
`docs/superpowers/specs/2026-11-05-pidge-2-ground-up-rethink-design.md`. There is no compatibility
with 1.x commands, tool names or ids; mailboxes, tokens and settings carry over.

### Added

- **Keychain:** parallel calls share one token refresh, a refused keychain is not asked again for
  five minutes, and pidge gives up with a clear message after two minutes without an answer.
- **Message headers:** `pidge mail read m12 --headers` (`headers=true` in MCP) shows the internet
  headers, for delivery problems and SPF, DKIM and DMARC checks.
- **Gmail and Google Calendar** next to Microsoft 365 and Outlook.com (`pidge account add --provider
  google`, or `accounts action=connect provider=google` hosted). Bring your own Google OAuth client:
  `docs/gmail.md`.
- **Local MCP server:** `pidge mcp serve` gives Claude Desktop, Cowork and any stdio MCP client the
  same tools as the hosted server, with no hosting.
- **One set of operations everywhere** (CLI, skill, local MCP, hosted MCP): `mail_brief`,
  `mail_find`, `mail_read`, `mail_triage`, `mail_act`, `mail_draft`, `mail_send`,
  `mail_attachment`, `mail_setup`, `calendar_agenda`, `calendar_event`, `calendar_act`,
  `calendar_respond`, `calendar_availability`, `accounts`. The CLI's `pidge mail ...` and
  `pidge calendar ...` commands are built from them; `pidge op <name> --input <json>` runs any of
  them with its exact MCP input.
- **A local index** of recent mail (90 days by default), kept current with Graph delta and Gmail
  history: "what's new" means since you last looked, and sets ("all receipts", "all commercials")
  are one query. Short ids: `m12`, `e3`, `d4`, `p5`.
- **What a message is:** kinds (receipt, newsletter, promotion, notification, social, invite,
  personal), your categories, and importance with a reason (VIP, a reply to you, a question to you,
  a deadline, an invitation). Your own AI key is optional; unsure messages go back to the agent to
  judge, and its verdicts are remembered.
- **Inbox triage in passes:** sweeps of bulk mail (one yes clears a group), small batches of
  routine mail, then what matters one by one with a suggested action. Every answer says what comes
  next, and acting on the current message by any route moves on.
- **Plans** for bulk and selector-based changes and for calendar changes that e-mail people, with
  the count, examples, who is notified and the unsure messages; **undo** for mail changes.
- **Sending with a hold:** 10 s, 30 s or 2 min depending on risk (first mail to an address,
  forwards, attachments, many recipients), cancellable; mail with identity or card numbers,
  credentials or more than 20 recipients waits for approval.
- **Calendar:** `calendar_act` clears a day (cancel, decline or delete per event, listing who is
  told), `add_attendees` / `remove_attendees` ("invite this person"), events from an e-mail's
  `.ics`, recurring scope, `calendar_availability` with other people where the account allows.
- Hosted: preferences in Azure Blob storage, a per-user index on the replica, `minReplicas` 1 by
  default (no cold start), Google client settings in the Bicep template.

### Changed

- Mail changes answer at once and run in the background; failures are reported on the next answer.
- Microsoft Graph ids are immutable ids, so ids survive moves.
- Hosted users' 1.x review categories, rules and examples, timezone, default sender and trusted
  senders carry over to the new preferences on first use.
- `pidge skill` replaces `pidge ai skill --emit` and is generated from the operations and the same
  playbooks as the MCP server instructions.
- The renderer's fixture snapshots live in `pidge-core`; `pidge debug raw-html <id>` captures a
  message for a new fixture.
- MSRV 1.89 (rusqlite 0.41).

### Removed

- The 1.x CLI commands (`mail list/show/search/...`, `calendar new/edit/...`, `drafts`, `trust`,
  `contacts`, `categorize`, `watch`, `mail delta`, `config`, `ai classify`), the full-screen
  compose forms, inline images in the terminal, and guardrails config (replaced by the policy in
  `pidge mail setup`).
- The 1.x MCP tools and prompts, mailbox category sync and `prune_mailboxes` (`mail_setup
  action=label_mail` writes categories onto recent mail instead).

## [1.7.7] - 2026-10-11

### Changed

- Releases deploy faster: the `Deploy MCP` job no longer builds the server image a second time in
  Azure, it copies the image the release just published to GHCR into the Azure registry
  (`az acr import`). The GHCR image is also tagged with the git tag (`v1.2.3`). A manual redeploy
  without a release still builds in Azure

## [1.7.6] - 2026-10-11

### Added

- Hosted MCP server: the pages a person sees have pictures. Connecting a mailbox shows the
  mailbox going to the pidge account, signing an app in shows the app connecting to pidge, the AI
  key page shows the key going to the account, and the done and error pages show the mascot. The
  names on them are page text laid over built-in templates (escaped, and split before the `@` when
  long), so the account a mailbox joins is the first thing you see. Pages now allow images from the
  server itself (`img-src 'self'`) and nothing else

## [1.7.5] - 2026-10-11

### Fixed

- Hosted MCP server: `/mcp` and the OAuth discovery, registration and token endpoints answer
  browsers cross-origin (CORS, with `WWW-Authenticate` exposed), so claude.ai's "Checking the
  server" step succeeds instead of "Couldn't check the server". The consent pages stay
  same-origin; none of these endpoints uses cookies

## [1.7.4] - 2026-10-11

### Fixed

- Hosted MCP server: yes/no and number parameters also accept the value as a string (`"true"`,
  `"3"`). Clients that cache an older tool list send parameters they don't know about as strings,
  which made new parameters such as `apply`, `enabled` or `days` unusable there until the client
  refreshed

## [1.7.3] - 2026-10-11

### Added

- `mail_categories action=prune_mailboxes`: on the user's request, leaves every mailbox with
  exactly pidge's categories in the same colours. It first lists what would go (the mailbox's own
  categories and the colour-only defaults, with how many messages carry each); only `apply=true`
  deletes them, and `remove_from_mail=true` also takes those names off the mail

### Changed

- A `sender:` rule now wins over a `domain:` rule wherever they sit in the category list, so one
  address (say a company's newsletter) can be carved out of its domain's category

## [1.7.2] - 2026-10-11

### Added

- **Mailbox categories in the hosted MCP server**, off by default:
  `mail_categories action=mailbox_sync enabled=true` puts pidge's categories in the user's
  mailboxes as the mailbox's own categories and on the mail a review sorts, so they show in the
  user's mail app. pidge's list stays the source of truth across mailboxes; a colour the user
  changes in a mailbox is adopted everywhere, a category they delete there is respected (pidge asks
  once whether to bring it back), a rename there is offered for everywhere, and the user's own
  categories and the colour-only defaults are never touched. On first use pidge offers to adopt the
  mailboxes' own named categories. Per mailbox with `account`; `restore` brings back one the user
  deleted there. Renaming or removing a pidge category follows into the mailboxes (removal asks
  whether to take it off the mail too)
- **Classify without a review**: `mail_categories action=sort_mail days=N` (1 = today, up to 31)
  sorts the inbox mail of the last N days, read and unread, answers with the per-category counts
  and tags the mail in the background, at most 500 messages per call
- **By category**: `mail_overview` and `mail_search` take `category` ("show me my Uppdrag mail"),
  and `mail_review_start` takes `category` (one or several) to go through just those; with mailbox
  categories on it reads the tagged mail straight from the mailbox
- `mail_categories action=add` takes `rules`, `example_ids` and `position` in the same call, and
  example ids can be a review's short ids
- The pidge app asks for `MailboxSettings.ReadWrite` at sign-in (needed to create and colour
  mailbox categories). Mailboxes connected before keep working: a token refresh never asks for a
  scope the sign-in did not grant. They are still tagged, and `accounts_list` says they need
  `accounts_connect` once for the rest

### Changed

- Reviews keep ChatGPT and other harnesses in the review: `mail_overview` no longer presents itself
  for going through the inbox, the server instructions open with the review rule, and every review
  response ends with one line saying to read it out and call `mail_review_next`
- Review responses are shorter: items carry short ids (`r1`, `r2`, ...; full ids still accepted),
  bodies are link text only, capped at 900 characters, a bulk action answers with its receipt and a
  one-line "Still on" reminder instead of the whole message again, and the position reads "9 left"
- Copies of one message (a duplicate delivery, the same mail in two mailboxes, the user's own
  forward) are one review item, marked "(2 copies)"; an action applies to every copy
- "needs reply" is said only when the AI is at least 70% sure, and never for bulk or machine-sent
  mail
- `mail_review_start` reads the mailing-list headers, loads the AI client and fetches the likely
  first bodies at the same time

### Security

- **Hosted MCP server, OAuth:** clients may register and authorize only redirects to `claude.ai`,
  `claude.com`, `chatgpt.com` and loopback (`PIDGE_MCP_REDIRECT_HOSTS` adds hosts); clients registered earlier
  with another host are refused at `/authorize`. At most 10 redirect URIs per client.
- Refresh tokens rotate on every refresh. Presenting a retired refresh token again revokes that
  client's refresh tokens (it must sign in again); the user's other clients are not affected.
  Refresh tokens issued before this release keep working: the first refresh starts the chain, and a client sending the same refresh twice within 30 seconds is not mistaken for theft.
- `/authorize` errors before the consent page (bad `response_type`, missing PKCE, unknown
  resource) show an error page instead of redirecting to the client.
- Consent and callback cookies use `__Host-` names over https. A connect link without a mailbox
  belongs to the first browser that continues to Microsoft from it.
- Every HTML page sends a strict `Content-Security-Policy`, `X-Frame-Options: DENY`,
  `Cache-Control: no-store` and `Referrer-Policy: no-referrer`.
- A mailbox is used by tools and download links only when its stored record names the caller as
  owner.
- Time ranges are capped (`Nd` at 3650 days, `from`/`to` at 10 years) and out-of-range dates are a
  usage error instead of a server panic.
- Updating a calendar event that has other attendees, and proposing a new time, count toward the
  30-sends-per-hour limit.
- Third-party names shown inline (attachments, folders, calendars, event subjects) are one line
  and capped at 120 characters; `List-Unsubscribe` web links are shown percent-encoded; an
  unsubscribe `mailto:` must be one plain address.
- Mailbox category sync, tagging, renames and removals only touch mailboxes whose stored record
  names the caller as owner, like every tool.

## [1.7.1] - 2026-10-11

### Fixed

- The `/ai` page for entering an AI key no longer says "This link was already opened in another
  browser" when the user opens it: chat apps (ChatGPT) and browsers fetch a link to preview it
  before the user clicks, and that fetch claimed the link. Opening the page now claims nothing;
  each form stays bound to its own browser, and the first successful save uses the link up. Its
  error pages are titled "pidge AI setup" instead of "pidge could not sign you in"

## [1.7.0] - 2026-10-11

### Added

- **Hands-free inbox review in the hosted MCP server**, built for voice harnesses (ChatGPT voice
  mode, Claude). `mail_review_start` picks the range itself (since the last review, narrowed to
  today when there is a lot, widened a few days back when there is little), sorts unread mail into
  the user's categories with the most important first, suggests a bulk clean-up of newsletters and
  promotions, and returns the first message. `mail_review_next` takes the decision on the current
  message (read, archive, delete, flag, keep unread, undo, or a whole category), applies it in the
  background and returns the next message in the same call: one tool call per message instead of
  three
- **Categories the user can talk through**: `mail_categories` lists, confirms, adds, renames,
  removes and reorders them, pins a sender or domain to one (rules), and learns from a real message
  (examples). Default categories are offered on first use
- **Sorting with the user's own AI key**: `accounts_connect_ai` returns a link to a page where the
  user enters a TypeSafe (Jev), OpenAI or Anthropic key; it is tested, stored in its own secret and
  never passes through the harness. One request per message carries every question, results are
  cached for a day, and without a key pidge sorts by mailing-list headers and automated senders
- **AI status that tells the user what to fix**: out of credits, a rejected key or a failing setup
  is reported once per review (and in `accounts_list`), and the provider is retried at most hourly.
  A tip about adding a key appears at most once per 90 days, only when a large review sorted poorly,
  and `accounts_update ai_hints=false` turns it off
- The `triage_inbox` prompt now runs a review

### Changed

- Ailloy 3.1 (typed error kinds tell out-of-credits from bad keys and rate limits). The server
  depends on Ailloy without its config TUI; the CLI keeps it

## [1.6.0] - 2026-10-08

### Changed

- **Config and cache directories follow the XDG layout on macOS too**, the same as Ailloy and
  every MKLab tool. On Linux and macOS, config (`config.yaml`, file-stored tokens in `tokens/`,
  MCP sessions in `mcp/`) lives in `$XDG_CONFIG_HOME/pidge` (default `~/.config/pidge`) and caches
  (messages, events, contacts, classify, update check) in `$XDG_CACHE_HOME/pidge` (default
  `~/.cache/pidge`). XDG variables count only when they are absolute paths. Windows keeps
  `%APPDATA%\pidge` and `%LOCALAPPDATA%\pidge`. Linux is unchanged. A new `pidge_core::paths`
  module is the single place that decides.
- **Breaking on macOS, no migration**: pidge no longer reads `~/Library/Application Support/pidge`
  or `~/Library/Caches/pidge`. Move your config (accounts, file-stored tokens, MCP sessions) or
  sign in again; tokens in the OS keychain are unaffected. The cache can simply be deleted, or
  moved:

  ```sh
  mkdir -p ~/.config ~/.cache
  mv ~/Library/Application\ Support/pidge ~/.config/pidge
  mv ~/Library/Caches/pidge ~/.cache/pidge
  ```

  (If you set `XDG_CONFIG_HOME` or `XDG_CACHE_HOME`, move into `$XDG_CONFIG_HOME/pidge` and
  `$XDG_CACHE_HOME/pidge` instead.)

## [1.5.1] - 2026-10-07

### Changed

- **YAML library: `serde_yaml` is replaced by `serde_norway` 0.9**, the maintained drop-in fork of
  the deprecated `serde_yaml`, now used across all MKLab tools. `config.yaml` is read and written
  exactly as before (a new test pins the written bytes), so there is no format change and no
  migration.
- **Dependencies: ailloy 3.0.1**, which moves ailloy to `serde_norway` too, so only one YAML stack
  is built. Plus a `cargo update` of everything else. MSRV stays at Rust 1.88.
- **CI guards against em-dashes.** Docs, help text and error messages are em-dash free, and the CI
  check job now fails on any em-dash (U+2014) in the repository. CLAUDE.md gains a Writing style
  section saying so.

## [1.5.0] - 2026-10-07

### Changed

- **pidge is now presented as the e-mail and calendar client for your AI agent.** The README is
  rewritten around that: why it matters, a short agent session, and two ways in (CLI plus agent
  skill, or the MCP server), with a "What's new" link up top. The full command tour moved to
  `docs/usage.md` and the release process to `DEVELOPMENT.md`. `pidge --help`, the crate
  descriptions and keywords say the same thing, and `docs/mcp.md` notes that the reference server
  is invite-only.

- **No more em-dashes.** Help text, error messages, the emitted skill and every document use
  commas, colons or parentheses instead.

- **Dependencies refreshed: ailloy 3.0.** pidge now builds on ailloy 3.0 (which adds the `eval`
  capability and the `typesafe` provider) and rmcp 3.5, plus a `cargo update` of everything else.
  pidge's AI features still use only the `chat` capability, so `pidge ai` status and config are
  unchanged. Note for mixed setups: once an ailloy 3.0 tool writes an `eval` capability or a
  `typesafe` node into the shared `~/.config/ailloy/config.yaml`, tools still built on ailloy 2.x
  can no longer read that file, so upgrade them together. MSRV stays at Rust 1.88.
- **CI: Node 24 actions throughout the release workflow.** The MCP image and deploy jobs move to
  `docker/setup-buildx-action@v4`, `docker/login-action@v4`, `docker/metadata-action@v6`,
  `docker/build-push-action@v7` and `azure/login` v3.1.0 (SHA-pinned). Release binaries remain
  built with `cargo auditable`, with a CycloneDX SBOM per target attached to each GitHub Release.

### Fixed

- **The emitted SKILL.md frontmatter is valid YAML again.** The `description:` value contained
  `: `, which strict YAML parsers reject; it is now quoted.

## [1.4.2] - 2026-09-23

### Changed

- **The AI harness is told to route mail to pidge.** The MCP server's instructions now open by
  saying pidge *is* the user's e-mail and calendar and that no other mail or calendar connector
  should be used; every tool description leads with "E-mail:" or "Calendar:"; `pidge mcp connect`
  prints a one-line instruction to paste into the harness's memory; and `docs/mcp.md` has a
  "Make sure the agent picks pidge" section. Before, a harness with an idle Gmail connector could
  pick that for "send an e-mail".
- **Provider-neutral wording.** Nothing in pidge is named or described as Outlook any more (the
  server info, instructions, the emitted CLI skill, reminders): pidge is the user's e-mail and
  calendar, which today means Microsoft 365 and personal Microsoft accounts.

## [1.4.1] - 2026-09-23

### Security

Findings of a full security review of the CLI and the hosted MCP server (`docs/security-review-2026-09-23.md`
has the report: what was checked, what was found, what was fixed, what to consider next).

- **pidge-mcp: a Microsoft sign-in URL lifted from one browser no longer completes in another.** The
  Continue step of both the sign-in and the connect flow now sets a cookie that `/callback` requires.
  Before, anyone could start a sign-in for their own OAuth client (or a connect link for their own
  pidge account), take the Microsoft URL it redirected to, and hand it to a victim as a "sign in to
  pidge" link: the victim's Microsoft sign-in would have issued the starter's client a token for the
  victim's mailbox, or bound the victim's mailbox to the starter's account.
- **pidge-mcp: Graph ids are confined to their token alphabet.** `..\..\users\<address>\messages\<id>`
  passed the old denylist (only `/`, `?`, `#`, `%` and whitespace were refused) and the URL parser
  folds `\` to `/`, so a prompt-injected agent could have addressed shared or delegated mailboxes
  the Microsoft account can reach but never connected to pidge.
- **pidge-mcp: calendar invitations, attendee changes, cancellation notes and RSVP messages count
  against the 30-per-hour send cap**, and the server instructions say they are e-mails needing the
  same approval as a send. They were an uncapped, preview-free outbound channel.
- **pidge-mcp: the draft preview keeps a reply's recipients and subject inside the untrusted
  block** with the body, since on a reply they are the original sender's text.
- **pidge-mcp: mailbox secret names carry a hash suffix**, so two addresses that differ only in
  punctuation (`jane.doe@` / `jane-doe@`) no longer share one Key Vault secret; a second allowlisted
  user could otherwise have locked the first out of signing in. Secrets stored under the old name
  are still read and move to the new name on their next refresh.
- **CLI: e-mail content can no longer drive the terminal.** Control characters (ESC, C1, …) are
  stripped from subjects, sender names, bodies, previews, attachment and folder names, event text
  and attendee names where Graph data becomes pidge types, and again from rendered HTML (where
  `&#27;` decodes late). A message could otherwise forge OSC 8 hyperlinks, overwrite earlier lines
  or retitle the window in `pidge mail`/`mail show`.
- **CLI: `mail unsubscribe` by `mailto:` is a send.** It is now gated by `guardrails.send` as well
  as `guardrails.unsubscribe`, always sends the body `unsubscribe`, and uses at most 100 characters
  of the header's subject. A `List-Unsubscribe: <mailto:anyone?subject=…&body=…>` header could
  otherwise have made the user send attacker-written mail to an attacker-chosen address with `-y`.
- **CLI: guardrails fail closed.** A `config.yaml` that cannot be read now refuses the action
  instead of treating every policy as `allow`; `config.yaml` is also written atomically.
- **CLI: the browser opener only accepts plain http(s) links**, and on Windows quotes the URL as
  one raw `cmd.exe` argument. A connect link in a hostile MCP server's reply could otherwise have
  run commands (`&calc.exe`), and legitimate URLs with `&` were cut short there.
- **CLI: `pidge mcp connect` requires an https server** (http only for localhost), and the local
  `--store=file` token directory is created `0700`.

## [1.4.0] - 2026-09-22

### Added

- Multi-select batch delete and move for mail: `mail delete` and `mail move` now accept several
  hash fragments at once (space-separated) to act on an exact hand-picked set of messages in one
  call via Microsoft Graph `$batch`, instead of one fragment at a time. Requires `-y` when more
  than one fragment is given, since there's no per-message prompt for a batch this size. Unresolvable
  fragments are reported and skipped rather than aborting the whole run. Existing single-fragment
  and bulk (`--from`/`--older-than`) modes are unchanged.

## [1.3.0] - 2026-09-22

### Changed

- `reqwest` upgraded 0.12 → 0.13 (feature `rustls-tls-native-roots` renamed `rustls`; ailloy bumped
  to 2.2 in lockstep so only one TLS stack (rustls + aws-lc-rs) gets compiled in). `form` and
  `query` are no longer bundled by default in 0.13, so both are now enabled explicitly (pidge-client's
  OAuth token requests use `.form()`, its Graph calls use `.query()`). Building from source on
  Windows now needs NASM and CMake on `PATH`; `release.yml`'s Windows build installs NASM via
  `ilammy/setup-nasm@v1`. `cargo binstall` and Homebrew are unaffected (pre-built binaries).

## [1.2.0] - 2026-09-22

### Added

- Outlook reminders on calendar events: `calendar new --reminder <spec>` and
  `calendar edit --reminder <spec>` set `isReminderOn` / `reminderMinutesBeforeStart`.
  The spec is a duration (`15m`, `2h`, `1d`, `1d2h`, `1w`), plain minutes (`30`), or `off`.
  Omitting the flag keeps Graph's default on create and preserves the existing setting on
  edit; `calendar duplicate` copies the source event's reminder. `calendar show` prints a
  `Remind:` line and the JSON `Event` carries `reminder_minutes` (`null` when off).

### Fixed

- `calendar edit` without `--body`/`--body-file` no longer rewrites the event body: it used to
  re-send the stored HTML body as `contentType: text`, which escaped every tag into visible
  `&lt;html&gt;…` text. The body is now left out of the PATCH so Graph keeps it as is.
- `calendar duplicate` copies an HTML body as HTML instead of text.

## [1.1.2] - 2026-09-22

### Changed

- Dependencies: Ailloy 2.1.1 → 2.1.2 (lockfile-only upstream patch: lockfile refresh plus a
  CI/release-process migration on ailloy's side, no API change) plus a `cargo update` refresh
  across the lockfile. No manifest requirement changed; `reqwest` stays on 0.12 to share a single
  TLS stack with Ailloy, and `serde_yaml` stays on 0.9. MSRV unchanged at 1.88.
- Release tooling: ported `.claude/commands/release.md` to `.claude/skills/release/SKILL.md`
  (matching the `rusty-tmpl` template's skill format); updated README.md and CLAUDE.md to point
  at the new path.

## [1.1.1] - 2026-09-16

### Changed

- Dependencies: Ailloy 2.1.0 → 2.1.1 (lockfile-only upstream patch, no API change) plus
  `cargo update` across the lockfile (clap 4.6.7, clap_complete 4.6.11, rustls 0.23.45, quinn
  0.11.12, among others). No manifest requirement changed; `reqwest` stays on 0.12 to share a
  single TLS stack with Ailloy, and `serde_yaml` stays on 0.9. MSRV unchanged at 1.88.
- CI and release workflows lint with `cargo clippy --workspace --all-targets`, so tests, examples
  and benches are held to the same zero-warning bar as the library and binary code (matching
  the `rusty-tmpl` template). The `/release` command runs the same gate and refreshes the stable
  toolchain first.
- README gains a "Releasing" section describing the release pipeline and its required secrets.

## [1.1.0] - 2026-09-06

### Added

- Supply-chain transparency for release builds: binaries are built with `cargo auditable`
  (dependency list embedded in the executable, readable with `cargo audit bin` or `syft`), and
  a per-target CycloneDX 1.5 SBOM (`pidge-vX.Y.Z-<target>.cdx.json`) is attached to every
  GitHub release. See the SBOM section in `INSTALL.md`.

### Changed

- Dependencies upgraded to current majors: Ailloy 1.0 → 2.1, `keyring` 3 → 4, `html2text`
  0.12 → 0.17, `comfy-table` 7 → 8, `ratatui` 0.29 → 0.30, `crossterm` 0.28 → 0.29,
  `inquire` 0.7 → 0.9, `viuer` 0.9 → 0.11, `rand` 0.9 → 0.10, `base64` 0.22 → 0.23,
  `sha2` 0.10 → 0.11, `linkify` 0.10 → 0.11, `dirs` 6 → 7, `colored` 3 → 3.1, `clap` 4.5 → 4.6,
  `tokio` 1.40 → 1.53, plus `cargo update` across the lockfile. `reqwest` stays on 0.12 to share
  a single TLS stack with Ailloy.
- The compose form's text-area widget moved from `tui-textarea` (stuck on ratatui 0.29) to
  `ratatui-textarea`, the ratatui project's successor crate, so a single ratatui/crossterm pair is
  linked. No behaviour change.
- Keychain backend on Linux: `keyring` 4 stores tokens in the Secret Service (D-Bus, persistent)
  instead of the kernel keyutils session keyring. macOS Keychain and Windows Credential Manager
  entries are unchanged, so existing sign-ins keep working there; Linux users sign in again once.
- HTML e-mail rendering (`mail show`, list previews) now uses `html2text` 0.17. Non-breaking
  spaces are folded to plain spaces so padded layout cells still collapse; minor inline-whitespace
  differences around separators are possible.
- Minimum supported Rust version raised from 1.85 to 1.88 (required by Ailloy 2.1, ratatui 0.30
  and keyring 4).
- CI/release workflows moved to the Node 24 action majors (`actions/checkout@v7`).

## [1.0.0] - 2026-07-07

The agent-grade release: pidge now *enforces* reliability, control, and
token-efficiency instead of hoping agents behave.

### Added

- **Reliability**: every Graph call retries 429/503/504 honoring
  `Retry-After` (typed `Throttled` after exhaustion); bulk move/archive/
  delete use Graph `$batch` (20 per round-trip, per-item re-batching);
  exact multi-account **cursor pagination** (`--cursor` / `next_cursor` on
  mail list/search + calendar list); differentiated **exit codes**
  (0/1/2/3/4/5/6) and a machine-readable error envelope on stderr with
  `--json`.
- **Delta + watch**: `pidge mail delta` / `pidge calendar delta` return
  only what changed since the cursor; `pidge watch` streams JSONL events
  (mail + calendar) on an interval, auto-re-bootstraps expired delta
  streams, and resumes from `--state-file`.
- **Guardrails**: per-action-class policy (`guardrails.send|delete|cancel|
  rsvp|bulk|unsubscribe` = allow|confirm|deny) enforced by pidge itself:
  `confirm` requires an interactive human even with `-y`. Global
  `--dry-run` prints what would happen (with the guardrail verdict).
- **Threads**: `pidge mail thread <hash>` (whole conversation, oldest
  first), `mail list --threads` grouping; `conversation_id` in JSON.
- **Token-thrift**: global `--fields` projection and `--max-chars`
  truncation for all agent JSON output.
- Typed fragment errors (`not_found` / `ambiguous`, exit 4).

### Changed

- Search results are now sorted by received time (desc).
- README/skill corrected: sign-in is browser auth-code+PKCE (not device
  code); the emitted SKILL.md covers cursors, delta/watch, exit codes,
  guardrails, threads, and token-thrift.
- Deps: colored 3, rand 0.9.

## [0.4.11] - 2026-07-07

### Changed

- Upgraded to ailloy 1.0: Azure OpenAI / Microsoft Foundry requests now use
  the unified `/openai/v1/` surface, models that reject sampling parameters
  are retried automatically, and current default models (gpt-5.4-mini,
  claude-sonnet-5) replace retiring ones.

## [0.4.10] - 2026-07-01

### Changed

- **README reorganized for first-time installs.** Install instructions were buried after several usage sections that already assumed `pidge` was on `PATH`. A condensed install → sign-in → try-it Quick Start now leads the README right after Status.

## [0.4.9] - 2026-06-28

### Fixed

- **Calendar events were stored two hours off (timezone double-conversion).** `calendar new` formatted the event's UTC clock but labelled it with the local zone (e.g. `Europe/Stockholm`), so Microsoft Graph re-interpreted the time as local and shifted it again. A 10:00 Stockholm booking was stored as `06:00Z` (08:00 local) instead of `08:00Z` (10:00 local). The outgoing `start`/`end` payload now labels its UTC clock as `"UTC"`. `calendar edit` and `move-time` were unaffected in practice (they reuse the event's stored `"UTC"` zone) but are covered by the same hardening. Guarded by a regression test.

## [0.4.8] - 2026-06-15

### Added

- **AI e-mail classification.** `pidge ai classify` labels e-mail(s) using the configured AI provider (via ailloy) against a user-defined prompt: a single message by hash, arbitrary `--text` (handy for testing a prompt), or a batch selected with `--from`/`--older-than`/`--folder`/`-n` and run `--parallel N` at a time. Classification is multi-label aware (a message can be both `receipt` and `ticket`); `--labels a,b,c` validates the answer against an allowed set (out-of-set → `unknown`); `--set-category` writes the result to the message's native Outlook categories. Results are cached by message-id + prompt hash (`--no-cache` to bypass). The primary use case is an AI agent reading the label off stdout (`--json` for structured output) and then acting on it.
- **`pidge categorize`**: manage a message's native Outlook categories directly: `show` / `set` / `add` / `clear`.
- **`pidge config`**: git-style get/set/unset/show for pidge's own settings, with `classify.prompt`, `classify.parallel`, `classify.cache`, and `classify.labels` as defaults for `ai classify`. Multi-line values (the prompt) accept `--file <path>` or `-` for stdin. Distinct from `pidge ai config`, which configures the AI provider.

## [0.4.7] - 2026-06-15

### Added

- **Nested folders.** `mail move` and `mail mkdir` now accept a `/`-separated path: `mail move <hash> --to "Kvitton/MKLab"` files under the `MKLab` child of a top-level `Kvitton` folder, creating each missing level. Matching is case-insensitive per level. Backed by new Graph `childFolders` list/create endpoints.
- **`mail rmdir <path>`.** Delete a folder (its contents move to Deleted Items, so it's recoverable) in each account; supports nested paths and requires `-y`. Rounds out the folder surface (create / list / move / delete).
- **`mail list --folder <path>`.** List the messages in any folder (including nested paths like `Kvitton/MKLab`) instead of the Inbox. Works with `--json`, `--compact`, `--table`, and `-n`, so you can audit or script over a custom folder's contents.
- **Recursive folder listing.** `mail folders` now shows child folders indented under their parent, with per-folder total/unread counts at every level.

### Fixed

- **CLI could hang indefinitely after running a command** when the background crates.io update check stalled (flaky DNS, captive portal, offline). The program awaited the update-check task before exiting with no upper bound; a blocked HTTP request therefore wedged the process *after* its work was done. The wait is now capped at 2 seconds, and the update-check HTTP client has its own 3-second connect/request timeout.

## [0.4.6] - 2026-06-15

### Added

- **Custom folders: move, list, and create.** New `pidge mail move <hash> --to <folder>` files a message into a folder, creating the folder at the top level if it doesn't exist (matched case-insensitively against existing folders). Bulk mode mirrors `mail archive`/`mail delete`: `--from <sender>` (sweeps every folder via Graph `$search`) and `--older-than <spec>` (walks the Inbox by date), both gated on `-y`, with the same 4-in-flight + exponential-backoff throttling. `pidge mail folders` lists every account's folders with total/unread counts (`--json` for scripting), and `pidge mail mkdir <name>` creates a folder per account idempotently, handy for setting up a consistent set of folders before sorting mail into them. Backed by new Graph endpoints (`GET`/`POST /me/mailFolders`) on the client.

## [0.4.5] - 2026-06-03

### Added

- **Download received attachments.** New `pidge mail attachments list <hash>` shows a message's file attachments (name, size, type) and `pidge mail attachments save <hash> [name]` writes them to disk. With no name every non-inline attachment is saved; a case-insensitive filename substring grabs one (ambiguous or no match errors with the candidates listed). `-o <path>` chooses the destination: a directory keeps original names, a file path renames a single attachment, defaulting to the user's Downloads folder. `--include-inline` also pulls embedded images; `-f`/`--force` overwrites existing files (otherwise an existing target is refused). The emitted AI skill documents the new surface.

## [0.4.4] - 2026-05-24

### Added

- **Bulk archive and bulk delete by sender.** `pidge mail archive` and `pidge mail delete` gain a repeatable `--from <sender>` flag (combinable with `--older-than`) that searches every folder per sender and moves matching messages in one call. Sender mode runs Graph `$search` per address, so marketing mail that Outlook auto-routes to Junk gets swept along with whatever is still in the Inbox. Concurrency is capped at 4 in-flight with exponential-backoff retry on HTTP 429 to stay under Graph's per-mailbox throttling. Both bulk surfaces still require explicit `-y`.

### Fixed

- `mail reply`, `mail reply-all`, and `mail forward` now preserve paragraph and line breaks in the comment when the source message body is HTML (which Outlook always serves). Previously Graph's `/reply`-style endpoints collapsed user-typed newlines because their `comment` parameter is treated as inline text inside the HTML body. Pidge now sends the comment as well-formed `<p>` / `<br>` HTML via a `createReply` + GET + PATCH dance, splicing it in above the auto-generated quoted text.

## [0.4.3] - 2026-05-21

### Added

- **Contact name resolution.** New `pidge contacts refresh` builds a local name → e-mail index from recent inbox senders and calendar organizer/attendees (default ±365 day window, per-account). `pidge contacts find <query>` searches it (case-insensitive substring on name, e-mail, or local-part; exact e-mail match wins).
- **Inline `@name` syntax.** Tokens in `--invite`, `--invite-optional`, `--to`, `--cc`, and `--bcc` that start with `@` resolve against the index; bare e-mails without `@` prefix are passed through unchanged (fully non-breaking). Multi-match resolution errors with every candidate listed (most recently seen first, capped at 8) rather than prompting, for agent-friendly deterministic failure.
- AI skill emit documents the contacts surface and the inline-resolution convention.

## [0.4.2] - 2026-05-21

### Added

- `pidge calendar list`, `calendar search`, and `calendar show` now include a `hash` field as the first key in each event's JSON output, matching the 8-char short hash printed in the human card view. Agents can pipe `--json` output directly into follow-up commands (`show`, `move-time`, `delete`, …) without re-running pidge to recover the hash. Non-breaking: the existing `id` field (full Graph ID) is unchanged.
- `pidge calendar search` learned `--from <date>` and `--to <date>` flags to scope the window of events to consider (defaults to ±365 days from now).

### Fixed

- `pidge calendar search` no longer crashes with `Microsoft Graph: 501 SearchEvents: The parameter $search is not currently supported on the Events resource.` Graph's `$search` parameter is not implemented for the Events resource; pidge now fetches the calendar view over the configured window and applies a case-insensitive substring filter client-side across subject, body preview, location, organizer, and attendees. The `--limit` flag now caps post-filter matches; per-account fetch capacity is 500 events per window.

## [0.4.1] - 2026-05-21

### Fixed

- `pidge calendar move-time`, `calendar duplicate`, and `calendar edit` (when `--tz` is not given) now interpret naive ISO datetimes like `2026-05-21T16:45` in the user's **local** timezone instead of the event's storage timezone. Previously, events stored as `tz: "UTC"` (Outlook's default for many events) caused naive input to be parsed as UTC, silently shifting times by the local offset (e.g. typing `16:45` produced 18:45 Stockholm). Added `commands::time::input_tz` to document and enforce this contract at every call site that turns a CLI time string into a `DateTime<Utc>`.

## [0.4.0] - 2026-05-21

### Added

- **`pidge calendar` surface**: full calendar management against Microsoft Graph:
  - `pidge calendar list` (default: today + next 7 days; `--today` / `--tomorrow` / `--week` / `--month` / `--from`/`--to` for arbitrary windows)
  - `pidge calendar show <hash>`: full details including attendees, organizer, RSVP states, recurrence, and online meeting URL
  - `pidge calendar search <query>`: KQL `$search` across events
  - `pidge calendar new`: title/start/end, optional location/body, required + optional attendees (Graph auto-sends invitations), recurrence presets (`--repeat daily|weekly|monthly|yearly` with `--on`, `--until`, `--count`, `--interval`), and `--online` to attach a Microsoft Teams meeting
  - `pidge calendar edit <hash>` and `pidge calendar move-time <hash>` (`--series` for recurring events)
  - `pidge calendar duplicate <hash>`: use an existing event as a template
  - `pidge calendar delete <hash>` (silent) and `pidge calendar cancel <hash>` (organizer-only; sends notices)
  - `pidge calendar move <hash> --to <calendar>`: move between calendars on the same account
  - `pidge calendar rsvp <hash> --accept|--tentative|--decline` (`--no-notify` skips the response email)
  - `pidge calendar calendars`: enumerate calendars on each account
- **Local-TZ display**: events stored as UTC + their original IANA zone; output formatted in the system's local time zone, with `--tz` to override.
- **`pidge calendar <hash>` shortcut**: bare-word fragments route to `calendar show`, mirroring the mail surface's ergonomics.
- **Core types**: `Event`, `Calendar`, `Attendee`, `RecurrencePattern`, `EventCache` (parallel to `MessageCache`).
- **AI skill emission** updated to document the calendar surface; description/keywords cover calendar, meeting, event, invite, schedule, and rsvp.

### Notes

- `Calendars.ReadWrite` was already in the requested OAuth scopes, so no re-auth is needed on existing accounts.
- The compose-form TUI wizard for `calendar new` is a stub. Pass `--title`, `--start`, etc. directly; the wizard lands in a follow-up.

## [0.3.1] - 2026-05-19

### Added

- **`pidge mail unsubscribe <hash>`**: opt out of a sender via the message's `List-Unsubscribe` header. Picks the best method per RFC 2369 + RFC 8058: HTTPS one-click POST when offered, otherwise a `mailto:` send from the receiving account, otherwise prints the URL for a manual click. Confirmation prompts by default; pass `-y` to skip.
- **Graph helper** `GraphClient::fetch_message_headers` exposes a message's `internetMessageHeaders` for any consumer that needs the raw RFC 5322 headers.

### Notes

- The HTTPS one-click POST uses a fresh `reqwest::Client` (not the Graph one) so the bearer token never leaves Microsoft hosts. 10-second request timeout to keep misbehaving senders from hanging the CLI.
- The emitted skill template (`pidge ai skill --emit`) documents the new command so AI agents can drive it without further prompting.

## [0.3.0] - 2026-05-19

### Added

- **Mail commands** (renamed from `inbox`): `pidge mail list`, `show`, `search`, `reply`, `reply-all`, `forward`, `mark-read`, `mark-unread`, `archive`, `flag`, `unflag`, `delete` (single + bulk-by-date with `-y` safety gate), and `new` (formerly `inbox send`)
- **Drafts:** `pidge drafts list/show/edit/send/delete` plus `pidge drafts attachments list/add/remove`
- **Full-screen TUI compose form** (ratatui + tui-textarea) replacing the line-by-line wizard; pre-fills from `--to/--subject/--body/--attach` flags
- **Attachments on compose** with a 3 MB simple-upload limit and a clear error past the threshold
- **`pidge mail` default switched to card layout** with a per-message preview and dim grey rule between cards; domain-only labels when a domain has a single signed-in account
- **New output flags** on `pidge mail list` and `pidge mail search`: `--table` (one row per message, pipe-friendly) and `--full` (entire body inline)
- **Richer previews:** message body fetched from Graph in its native content type; `📎` indicator surfaces messages with attachments
- **Pagination** on `pidge mail` via `-p`/`--page`
- **Full-text search** across all signed-in accounts via `pidge mail search`
- **`pidge ai skill --from-source`** mode emits a SKILL.md whose invocation prefix runs pidge via `cargo run` from the current working directory
- **AI-first repositioning** of README.md and CLAUDE.md: pidge is designed to be operated by AI coding agents on the user's behalf

### Changed

- **OAuth flow** replaced device-code with authorization-code + PKCE backed by a local HTTP redirect server (faster, fewer copy-paste steps, no polling)
- **`pidge auth` renamed to `pidge account`** across the board
- **`pidge inbox` renamed to `pidge mail`**; `inbox send` is now `mail new`
- **`pidge mail new`** drops the `-y` flag in favour of `--confirm` for opt-in TUI review; non-interactive sends require no extra flag when `--to/--subject/--body` are all provided
- **Empty subject/body warning** before sending
- **Compose validation:** stay in the form on errors and focus the offending field instead of aborting
- **TUI cursor** rendered only on the focused field
- **`pidge ai skill`** no longer ships `--reference`; the emitted skill teaches discovery via `pidge --help` so it keeps working as new commands ship

### Fixed

- Auto-backfill an empty `tenant_id` from the access-token JWT so personal-MSA accounts persist correctly
- Drop `contentId` from the attachment-list `$select` (Graph returns 400)
- Send an explicit `Content-Length: 0` on Graph's `/sendMail` endpoint
- Personal-MSA sign-in: register the native-client redirect URI

### Removed

- `crates/pidge/doc/ai-reference.md`, made obsolete by the new skill design (the SKILL.md now teaches discovery instead of bundling a static reference)
- `pidge ai skill --reference` flag (see above)

## [0.2.0] - 2026-05-14

### Added

- Initial repository scaffold: Cargo workspace with single-crate layout
- CLI skeleton with `clap` derive macros, ASCII banner, and version command
- Async runtime with `tokio`
- Logging via `tracing` with `-v`/`-vv` verbosity levels
- Colored output via `colored` (respects `--no-color`)
- AI integration via `ailloy` v0.7: `pidge ai status|test|enable|disable|config`
- AI agent skill emitter: `pidge ai skill --emit` and `--reference`
- Shell completions: static (`pidge completion <shell>`) and dynamic (`COMPLETE=<shell> pidge`)
- Background update checker (cached 24h, opt-out via `PIDGE_NO_UPDATE_CHECK`)
- CI/CD pipeline: GitHub Actions for build/test/lint, release workflow for cross-platform binaries, Homebrew tap, and crates.io publishing
- Workspace split into `pidge`, `pidge-core`, `pidge-client`
- OAuth 2.0 device code sign-in for Microsoft 365 and personal Microsoft accounts (`pidge auth login`)
- Multi-account support: `pidge auth list`, `pidge auth status`, `pidge auth logout`, `pidge auth default --send/--calendar`
- Tokens stored in OS keychain (macOS Keychain, Windows Credential Manager, Linux libsecret)
- `pidge inbox list`: list messages across all signed-in accounts, filterable by `--account`, `--unread`, `-n <limit>`, with both rich (default) and `-c`/`--compact` text rendering plus global `--json` output
- One-time setup script `scripts/register-pidge-app.sh` for registering the pidge app in Entra
- Global `--json` flag honored by `pidge inbox list`, `pidge auth list`, `pidge auth status`
- `pidge inbox list` shows a stable 8-char short hash ID per message; cached at `~/.cache/pidge/messages.json` for substring lookup by future `pidge inbox show`
- `pidge inbox list` rich layout: subject + 2-line preview, bold+magenta for unread, cyan for read; `--compact`/`-c` for the one-row-per-message style
- URLs in subject and preview text are OSC 8 hyperlinks (clickable in modern terminals)
- Cleaner table style: horizontal line under header only, no vertical borders
- `pidge inbox show <fragment>`: substring-lookup a message by its 8-char short hash and display headers, body (HTML rendered via `html2text`), and attachment list
- `pidge inbox show --mark-read` / `-r` to mark the message as read on the server after rendering
- `pidge inbox show --show-images` to force inline image rendering for one invocation regardless of trust list
- `pidge trust list/add/remove`: manage the trusted-senders list; inline images auto-render for trusted senders in image-capable terminals (Ghostty, Kitty, iTerm2) via the `viuer` crate
- Trusted senders stored at `trusted_senders:` in `~/.config/pidge/config.yaml` (case-insensitive matching)
- HTML body rendering rewritten on top of `html2text` rich + `raw_mode`: layout tables flatten to paragraphs, every `<a href>` span is wrapped inline with an OSC 8 hyperlink, `<img>` alt-text and tracking-pixel zero-width chars are suppressed, blank-line runs collapse to at most two
- Link text inside the OSC 8 wrap is now styled with ANSI underline + cyan so it's identifiable at a glance without hovering (respects `--no-color` / `NO_COLOR`)
- Subject value in `pidge inbox show` header rendered as bold bright-yellow for at-a-glance scanning
- Opt-in file-based token storage: `pidge auth login --store=file` writes refresh tokens to `~/.config/pidge/tokens/<email>.json` (mode 0600 on Unix) instead of the OS keychain. Useful for headless or repeated-build scenarios where keychain prompts are friction; the keychain remains the default and more secure backend.
- `pidge auth migrate-storage <email> --to <keychain|file>` moves an existing account's credentials between backends without forcing a re-login
- Snapshot-based unit tests for HTML body rendering: anonymized fixtures of real-world marketing emails (LinkedIn jobs digest, SpeedLedger newsletter) live in `crates/pidge/tests/fixtures/`. Five structural-invariant assertions plus byte-level snapshot diffs catch rendering regressions without hitting Microsoft Graph. Regenerate with `UPDATE_SNAPSHOTS=1 cargo test -p pidge render_html_`.
- Hidden `--raw-html` debug flag on `pidge inbox show` to capture an e-mail's HTML body verbatim for fixture-building when reporting bad rendering
