# Pidge 3.2: cards, tasks and what the log showed

Status: approved in conversation, 2026-12-01

## Why

The activity log from 25 November to 1 December (36 calls, three clients, all on MCP 2026-07-28):

- "Where are my parcels?" was answered with 18 parcels, and the agent still read 40 mails in four
  calls and put the FedEx window in the calendar by hand.
- Reading 5 to 10 messages took 9 to 10 seconds (50 to 150 ms before); four were read twice.
- Three searches of the whole mailbox stopped at exactly 4 seconds.
- "Sent ..." from Claude Code showed up 15 hours later on top of a ChatGPT answer.
- A closed case ("it is no longer possible to reply") was listed as needing a reply, also after the
  user had written again.
- Claude.ai, Claude Code and ChatGPT all declare MCP Apps (`ui`). Only Claude Code declares Tasks;
  forms are declared by Claude Code and only once by ChatGPT.

Voltrieve issue 19 (cards in Runa) brought three ideas that fit pidge: the server builds the card,
not the model; a button is a clear yes; the text answer stays complete without the card.

## Design

- **Bodies once.** `User::message` keeps a read message (not drafts) in the index for a week, at most
  2000; four requests per mailbox at a time.
- **Parcels.** `delivery::details` reads carrier, tracking number, expected time and tracking link
  from the subject and body. Parcels with the same number are one. New delivery mail is read ahead in
  the background on servers. The answer says the mails need no reading.
- **Searches** that run out of time go on in the background and land in the index.
- **Notes** of good news live 30 minutes; failures stay until told.
- **Needs a reply** drops for mail that cannot be answered and for mail answered since.
- **Cards.** One view for five tools. Its data travels in `_meta`, which is meant for the view.
  Buttons call `pidge_card` (visibility `app`) with a single-use token; a draft's token dies when the
  draft changes. A press is `Asking::Said`: no second question, the usual hold. Forms stay first
  where a client has them.
- **Tasks** for `mail_find everywhere=true` and `mail_attachment`, only for clients that declare
  them, owned by their user.

## Not verified

Cards and tasks are tested against the handler, not in a real client. Whether each host keeps
`_meta` from the model, and honours `visibility`, is the host's part of the specification: watch
the log (`"via": "card"`) after release.
