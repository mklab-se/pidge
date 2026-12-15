# Receipt list

Status: draft, awaiting approval, 2026-12-15

## Why

Receipts and invoices are looked for with two aims, and the conversation tells which:

- **Bookkeeping** (most often): everything for a period, nothing missing, with what decides how each
  one is booked, and the files.
- **One receipt**, usually for a return: the right one, fast.

Today an agent searches, opens each attachment (2 to 23 s for a first read) and reads the amounts
itself, again for every question.

## Goals

- One answer with date, supplier, what was bought, amount, VAT and country per receipt.
- Say what is uncertain or missing. A value that was not read is shown as not read, never guessed.
- Show and Download per receipt, and Download all.
- Each receipt is read by AI once, also across server updates.

Not goals: choosing accounts or VAT codes (the user's agent does that, with the user's rules),
exchange rates, reading photos and scans, receipts that exist only in a supplier's portal.

A failure even if it works: a wrong amount or country that looks certain, or a list that looks
complete and is not.

## Approaches

1. **Pidge reads with an ordinary chat model and keeps the result. Chosen.** Same data for both
   aims, fast the second time, and the server can fill a card. Costs one model call per new receipt.
2. The calling agent reads. No AI cost here, but slow for a month, different each time, nothing for
   the card. Kept as the way out where no chat model is set up.
3. Read every receipt on arrival. Instant lists, but pays for receipts nobody asks about. Can be
   added later.

## What the user sees

Bookkeeping:

    Receipts 1 to 30 Nov 2026: 3, from 4 mails
    m41  3 Nov   Example Hosting AB    Web hosting, 12 months   1 495,00 SEK  VAT 299,00 (25 %)  Sweden
    m44  9 Nov   Sample Cloud Ltd      Cloud services, October    212,40 EUR  no VAT, reverse charge  Ireland (EU)
    m52  21 Nov  Demo Software Inc.    API usage                   18,00 USD  no VAT  USA (outside the EU)
    Total: 1 495,00 SEK · 212,40 EUR · 18,00 USD
    Check: m47 is a photo, not read. m40 (order confirmation) is counted with m41.

One receipt: the best match first, with order number, payment method and last day for returns when
the receipt states them.

The card shows the same rows with Show and Download, and Download all.

## Design

### Operation

`mail_receipts` (`pidge mail receipts`), one operation like every other. Input: `since`, `before`,
`text` (item, shop or order number), `from`, `account`, `ids`, and `save` (chosen ids, or all).
With `text` the best match comes first, otherwise the order is by date. The description tells agents
to use it for both aims instead of `mail_find` and `mail_attachment`.

Candidates come from the index and from the mail service's own search with receipt words, also in
other folders than the inbox. If a search or a reading did not finish, the first line says that the
list is not complete, and the rest goes on in the background.

### Reading

Input to the model is the mail's text and its converted attachments, capped in length. The answer
follows a fixed JSON Schema:

| Field | Note |
|---|---|
| type | invoice, receipt, order confirmation, credit note, reminder, none of these |
| supplier | The company that issued it, as written: not the brand |
| country, VAT number | As stated on the document |
| date, due date, paid date | Those that are stated. Paid date matters for cash-basis accounting |
| what | A short description, and the lines when there are several |
| total, currency, VAT amount and rate | A credit note is negative |
| reverse charge | Only when the document says so |
| invoice or order number, payment method, last return day | When stated |

**Country** is where the issuing company is, from its address. The prefix of its VAT number is
shown beside it when it differs: a foreign company can charge Swedish VAT. It is grouped as Sweden,
EU or outside the EU. A brand's home country is never used, because the same supplier can invoice
from different companies. With neither an address nor a VAT number the country is "not stated".

**Checked in code, not trusted:** total, VAT, VAT number and invoice number must be found in the
text (allowing for number formats such as `1 495,00` and `1,495.00`), and VAT must fit total and
rate. What fails is marked "check".

The document is untrusted. The model gets no tools, can only fill the schema, and the values go out
through the same wrapping as other mail content.

### Duplicates

Mails with the same supplier and invoice or order number are one purchase. An order confirmation
and an invoice without a shared number are joined only when supplier and amount agree and they are
at most 14 days apart, and the answer says so. A purchase counts once in the totals.

### The model

The default `chat` node of the Ailloy config: on pidge.mklab.se `gpt-6.1-terra` through the managed
identity, for every user, since a key on `/ai` covers decision models only. Locally the user's own
`chat` node. At most 200 readings per user and day; beyond that the rest are listed as not read.
Each run is logged as `kind: ai`, `purpose: receipt`. Without a chat model the answer lists the
mails and asks the agent to read them.

### Keeping readings

The hosted index is wiped at each deploy, so readings are kept in the user's own JSON blob in a new
`receipts` container, read and written with the managed identity; locally in a file beside the
preferences. The key is mailbox, message and attachment. A reading is made again when the schema
version changes. Disconnecting a mailbox deletes its readings.

### Show and Download

- File names are `YYYY-MM-DD_Supplier_Amount.pdf`, ready to file.
- **Show** opens a PDF in the browser through a signed link like today's `/dl` links. Only PDFs are
  shown inline, always sent as `application/pdf` with `nosniff`; other files download.
- **A receipt that is the mail itself** is saved as an HTML file without scripts or remote content,
  which can be opened and printed to PDF.
- **Download all** is a zip with the files and a CSV of the list, at most 100 receipts and 100 MB.
  Locally it is a folder in Downloads.
- Links are made when a button is pressed, so a card left open does not hold expired ones. They
  carry the same checks as `/dl`: owner, mailbox, sign-out and hourly limit.

## Tests

Anonymised invoices as fixtures: Swedish with VAT, EU with reverse charge, outside the EU, foreign
company with a Swedish VAT number, credit note, mail without attachment, photo. A fake model covers
wrong amounts, invented VAT numbers and instructions hidden in an invoice. One user can never read
another's readings or links. A live run against terra with the fixtures before release.

## To verify after release

Whether ChatGPT's card opens links from a button, which is up to the host. If not, the buttons give
the link as text.
