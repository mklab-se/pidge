//! What a message *is*, from cheap deterministic signals: the provider's own
//! sorting (Focused/Other, Gmail's tabs), list headers, sender shapes and a
//! few subject words in Swedish and English. A kind is either confident or
//! not given at all: "unsure" is a fine answer, and the harness or the
//! user's AI decides those.

use pidge_core::provider::{BulkHint, MailItem};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Receipts, invoices, bills, order and payment confirmations.
    Receipt,
    /// Editorial mail the user subscribed to.
    Newsletter,
    /// Marketing, offers, ads ("commercials").
    Promotion,
    /// Automated notices from services: alerts, codes, status.
    Notification,
    /// Where a parcel is: shipped, out for delivery, to collect, delivered.
    Delivery,
    /// Social network notices.
    Social,
    /// Meeting invitations.
    Invite,
    /// From a person, written to the user.
    Personal,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::Receipt,
        Kind::Newsletter,
        Kind::Promotion,
        Kind::Notification,
        Kind::Delivery,
        Kind::Social,
        Kind::Invite,
        Kind::Personal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Receipt => "receipt",
            Kind::Newsletter => "newsletter",
            Kind::Promotion => "promotion",
            Kind::Notification => "notification",
            Kind::Delivery => "delivery",
            Kind::Social => "social",
            Kind::Invite => "invite",
            Kind::Personal => "personal",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "receipt" | "receipts" | "invoice" | "invoices" | "bill" | "bills" => Kind::Receipt,
            "newsletter" | "newsletters" => Kind::Newsletter,
            "promotion" | "promotions" | "commercial" | "commercials" | "ad" | "ads"
            | "marketing" | "spam" => Kind::Promotion,
            "notification" | "notifications" | "automated" => Kind::Notification,
            "delivery" | "deliveries" | "parcel" | "parcels" | "package" | "packages" => {
                Kind::Delivery
            }
            "social" => Kind::Social,
            "invite" | "invites" | "invitation" => Kind::Invite,
            "personal" => Kind::Personal,
            _ => return None,
        })
    }

    /// Plural, for counts read aloud.
    pub fn plural(self) -> &'static str {
        match self {
            Kind::Receipt => "receipts and bills",
            Kind::Newsletter => "newsletters",
            Kind::Promotion => "promotions",
            Kind::Notification => "notifications",
            Kind::Delivery => "deliveries",
            Kind::Social => "social notices",
            Kind::Invite => "invitations",
            Kind::Personal => "personal messages",
        }
    }

    /// Bulk kinds: safe to clear in a sweep.
    pub fn is_bulk(self) -> bool {
        matches!(
            self,
            Kind::Newsletter | Kind::Promotion | Kind::Notification | Kind::Social
        )
    }
}

const RECEIPT_WORDS: &[&str] = &[
    "kvitto",
    "faktura",
    "receipt",
    "invoice",
    "orderbekräftelse",
    "order confirmation",
    "betalningsbekräftelse",
    "payment confirmation",
    "payment received",
    "betalning mottagen",
    "betalningspåminnelse",
    "payment reminder",
    "förfallodag",
    "due date",
    "your bill",
    "din räkning",
    "e-faktura",
    "billing statement",
    "tack för ditt köp",
    "thanks for your purchase",
    "thank you for your purchase",
    "thank you for your order",
    "tack för din beställning",
    "beställningsbekräftelse",
    "betalningsavi",
    "inbetalningskort",
    "autogiro",
    "premieavi",
    "din betalning",
    "your payment",
    "payment successful",
    "betalning genomförd",
    "betalningen är genomförd",
    "har förnyats",
    "has been renewed",
    "subscription renewed",
    "renewal confirmation",
    "debitering",
];

/// Raise when the signals change: what they decided before is decided
/// again (what rules, the user's AI and the harness said stays).
pub const SIGNALS_VERSION: u32 = 2;

/// Whether a subject or preview speaks of a receipt or an invoice.
pub fn speaks_of_receipts(text: &str) -> bool {
    has_any(&text.to_lowercase(), RECEIPT_WORDS)
}

const RECEIPT_SENDERS: &[&str] = &[
    "klarna.",
    "paypal.",
    "stripe.com",
    "invoice",
    "faktura",
    "receipts",
    "kvitto",
];

const PROMO_WORDS: &[&str] = &[
    "rea",
    "sale",
    "erbjudande",
    "kampanj",
    "rabatt",
    "discount",
    "% off",
    "deal",
    "black friday",
    "cyber monday",
    "fri frakt",
    "free shipping",
    "nyheter i butik",
    "shop now",
    "handla nu",
    "limited time",
    "endast idag",
    "only today",
    "last chance",
    "sista chansen",
    "spara ",
    "save ",
    "%",
];

const NEWSLETTER_WORDS: &[&str] = &[
    "newsletter",
    "nyhetsbrev",
    "digest",
    "veckobrev",
    "weekly",
    "månadsbrev",
    "monthly update",
    "this week in",
    "veckans",
];

/// Replies generated by a mail or calendar system, whoever they come from.
const SYSTEM_REPLY_PREFIXES: &[&str] = &[
    "accepted:",
    "accepterad:",
    "tentative:",
    "preliminärt:",
    "declined:",
    "avböjd:",
    "automatic reply:",
    "autosvar:",
    "out of office:",
];

const NOTIFY_WORDS: &[&str] = &[
    "your order",
    "din order",
    "din beställning",
    "tracking",
    "verification code",
    "verifieringskod",
    "engångskod",
    "security alert",
    "säkerhetsvarning",
    "sign-in",
    "inloggning",
    "password",
    "lösenord",
    "your package",
    "ditt paket",
    "has shipped",
    "har skickats",
    "delivery",
    "leverans",
    "reminder:",
    "påminnelse:",
    "notification",
    "avisering",
    "status update",
];

const SOCIAL_DOMAINS: &[&str] = &[
    "linkedin.com",
    "facebookmail.com",
    "facebook.com",
    "instagram.com",
    "x.com",
    "twitter.com",
    "strava.com",
    "meetup.com",
];

pub(crate) fn automated_sender(address: &str) -> bool {
    let local = address.split('@').next().unwrap_or("").to_ascii_lowercase();
    [
        "noreply",
        "no-reply",
        "no_reply",
        "donotreply",
        "do-not-reply",
        "notifications",
        "notification",
        "notify",
        "alerts",
        "mailer-daemon",
        "bounce",
        "info",
        "news",
        "nyhetsbrev",
        "newsletter",
        "marketing",
        "kampanj",
        "hello",
        "team",
    ]
    .iter()
    .any(|w| {
        local == *w
            || local.starts_with(&format!("{w}."))
            || local.starts_with(&format!("{w}-"))
            || local.starts_with(&format!("{w}+"))
            || is_notice_local(&local)
    })
}

/// A sender address nobody reads: `no_reply@`, `donotreply@`, `x-noreply@`.
fn is_notice_local(local: &str) -> bool {
    [
        "noreply",
        "no-reply",
        "no_reply",
        "donotreply",
        "do-not-reply",
    ]
    .iter()
    .any(|w| local.contains(w))
}

/// Mass-mail sending domains: `mail.leica-camera.com`, `msg.flysas.com`,
/// `rides-marketing.bolt.eu`, `trx.mail2.disneyplus.com`.
fn bulk_domain(domain: &str) -> bool {
    let first = domain.split('.').next().unwrap_or("");
    let is_bulk_label = |l: &str| {
        matches!(
            l,
            "mail"
                | "mail2"
                | "email"
                | "em"
                | "news"
                | "newsletter"
                | "nyhetsbrev"
                | "mkt"
                | "msg"
                | "trx"
                | "send"
                | "mailer"
                | "mailing"
                | "updates"
                | "comms"
        )
    };
    domain.matches('.').count() >= 2 && (is_bulk_label(first) || first.contains("marketing"))
}

/// The sender's local part says it is a mailing, not a person.
fn mailing_local(local: &str) -> bool {
    [
        "news",
        "newsletter",
        "nyhetsbrev",
        "marketing",
        "kampanj",
        "info",
    ]
    .iter()
    .any(|w| {
        local == *w || local.starts_with(&format!("{w}.")) || local.starts_with(&format!("{w}-"))
    })
}

fn has_any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| {
        if w.len() <= 4 && !w.contains(' ') && !w.contains('%') {
            // Short words must stand alone: "rea" is not "area".
            text.split(|c: char| !c.is_alphanumeric()).any(|t| t == *w)
        } else {
            text.contains(w)
        }
    })
}

/// What the facts say, with confidence: `Some` only when it is near certain.
/// `knows_sender`: the user has written to this sender before.
pub fn signal_kind(m: &MailItem, knows_sender: bool) -> Option<Kind> {
    if m.is_invite {
        return Some(Kind::Invite);
    }
    let subject = m.subject.to_lowercase();
    let preview = m.preview.to_lowercase();
    let text = format!("{subject} {preview}");
    let from = m.from.address.to_ascii_lowercase();
    let domain = from.rsplit('@').next().unwrap_or("");
    let local = from.split('@').next().unwrap_or("");
    let automated = automated_sender(&from) || bulk_domain(domain);

    if SYSTEM_REPLY_PREFIXES.iter().any(|p| subject.starts_with(p)) {
        return Some(Kind::Notification);
    }
    if crate::delivery::status(m).is_some() && !(knows_sender && !automated) {
        return Some(Kind::Delivery);
    }
    if has_any(&subject, RECEIPT_WORDS)
        || (RECEIPT_SENDERS.iter().any(|s| from.contains(s)) && has_any(&text, RECEIPT_WORDS))
        // A machine sending a file and saying "invoice": the file is the bill.
        || (automated && m.has_attachments && has_any(&preview, RECEIPT_WORDS))
    {
        return Some(Kind::Receipt);
    }
    if knows_sender && !automated && !m.list_unsubscribe {
        return Some(Kind::Personal);
    }
    if SOCIAL_DOMAINS
        .iter()
        .any(|d| domain == *d || domain.ends_with(&format!(".{d}")))
        || m.bulk_hint == Some(BulkHint::Social)
    {
        return Some(Kind::Social);
    }
    match m.bulk_hint {
        Some(BulkHint::Promotions) => return Some(Kind::Promotion),
        Some(BulkHint::Forums) => return Some(Kind::Newsletter),
        _ => {}
    }
    let bulky = m.list_unsubscribe
        || matches!(m.bulk_hint, Some(BulkHint::Other) | Some(BulkHint::Updates))
        || automated;
    if bulky && has_any(&subject, PROMO_WORDS) {
        return Some(Kind::Promotion);
    }
    if bulky && has_any(&subject, NEWSLETTER_WORDS) {
        return Some(Kind::Newsletter);
    }
    if automated && has_any(&text, NOTIFY_WORDS) {
        return Some(Kind::Notification);
    }
    if m.bulk_hint == Some(BulkHint::Updates) && automated {
        return Some(Kind::Notification);
    }
    // Whatever else it is, a mailing list or a mass-mail domain is bulk.
    if m.list_unsubscribe || bulk_domain(domain) {
        return Some(if is_notice_local(local) {
            Kind::Notification
        } else {
            Kind::Newsletter
        });
    }
    if is_notice_local(local) {
        return Some(Kind::Notification);
    }
    if m.bulk_hint == Some(BulkHint::Other) && mailing_local(local) {
        return Some(Kind::Newsletter);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use pidge_core::MessageFrom;
    use pidge_core::provider::Folder;

    fn m(from: &str, subject: &str, hint: Option<BulkHint>, list: bool) -> MailItem {
        MailItem {
            account: "me@x".into(),
            id: "1".into(),
            thread_id: "t".into(),
            folder: Folder::Inbox,
            from: MessageFrom {
                name: String::new(),
                address: from.into(),
            },
            to: vec![],
            cc: vec![],
            subject: subject.into(),
            received_at: Utc::now(),
            preview: String::new(),
            unread: true,
            flagged: false,
            has_attachments: false,
            categories: vec![],
            bulk_hint: hint,
            list_unsubscribe: list,
            is_invite: false,
            message_id: String::new(),
        }
    }

    #[test]
    fn receipts_by_subject_in_both_languages() {
        assert_eq!(
            signal_kind(
                &m("no-reply@telia.se", "Din faktura för oktober", None, false),
                false
            ),
            Some(Kind::Receipt)
        );
        assert_eq!(
            signal_kind(
                &m("orders@shop.com", "Your receipt from Shop", None, false),
                false
            ),
            Some(Kind::Receipt)
        );
    }

    #[test]
    fn bills_renewals_and_payments_are_receipts() {
        for subject in [
            "Beställningsnummer 3948749937 har förnyats! Kvittoinformation inuti",
            "Förnyelsekvitto för beställningsnr 7047497678",
            "Betalningsavi december",
            "Your payment to Example Ltd",
            "Din betalning är mottagen",
            "Your subscription renewed",
        ] {
            assert_eq!(
                signal_kind(&m("donotreply@example.com", subject, None, false), false),
                Some(Kind::Receipt),
                "{subject}"
            );
        }
    }

    #[test]
    fn a_machine_sending_a_bill_as_a_file_sends_a_receipt() {
        let mut mail = m(
            "noreply@forsakring.example",
            "Dokument från oss",
            None,
            false,
        );
        mail.preview = "Här kommer din faktura för perioden".into();
        assert_ne!(signal_kind(&mail, false), Some(Kind::Receipt));
        mail.has_attachments = true;
        assert_eq!(signal_kind(&mail, false), Some(Kind::Receipt));
    }

    #[test]
    fn promotions_need_a_bulk_signal() {
        assert_eq!(
            signal_kind(
                &m(
                    "news@shop.se",
                    "REA: 30% på allt",
                    Some(BulkHint::Other),
                    true
                ),
                false
            ),
            Some(Kind::Promotion)
        );
        assert_eq!(
            signal_kind(
                &m("x@y.se", "Hej", Some(BulkHint::Promotions), false),
                false
            ),
            Some(Kind::Promotion)
        );
        // A colleague writing "rea" is not a promotion.
        assert_eq!(
            signal_kind(
                &m("anna@firma.se", "Om rean", Some(BulkHint::Focused), false),
                false
            ),
            None
        );
    }

    #[test]
    fn short_words_stand_alone() {
        assert!(!has_any("the area office", &["rea"]));
        assert!(has_any("stor rea nu", &["rea"]));
    }

    #[test]
    fn known_people_are_personal() {
        assert_eq!(
            signal_kind(
                &m("anna@x.se", "Middag?", Some(BulkHint::Focused), false),
                true
            ),
            Some(Kind::Personal)
        );
    }

    #[test]
    fn notifications_and_social() {
        assert_eq!(
            signal_kind(&m("noreply@bank.se", "Ny inloggning", None, false), false),
            Some(Kind::Notification)
        );
        assert_eq!(
            signal_kind(
                &m(
                    "messages-noreply@linkedin.com",
                    "You appeared in 4 searches",
                    None,
                    true
                ),
                false
            ),
            Some(Kind::Social)
        );
    }

    #[test]
    fn system_replies_are_notifications_even_from_people() {
        assert_eq!(
            signal_kind(
                &m("anna@x.se", "Accepterad: Bio med Anna", None, false),
                true
            ),
            Some(Kind::Notification)
        );
        assert_eq!(
            signal_kind(
                &m("anze@x.com", "Accepted: 1:1 Sun 25 Oct", None, false),
                false
            ),
            Some(Kind::Notification)
        );
    }

    #[test]
    fn mailings_are_bulk_without_any_subject_word() {
        let focused = Some(BulkHint::Focused);
        assert_eq!(
            signal_kind(
                &m("magnum@magnumphotos.com", "New prints", focused, true),
                false
            ),
            Some(Kind::Newsletter)
        );
        assert_eq!(
            signal_kind(
                &m("news@mail.leica-camera.com", "The M11", focused, false),
                false
            ),
            Some(Kind::Newsletter)
        );
        assert_eq!(
            signal_kind(
                &m(
                    "no_reply@email.apple.com",
                    "Your subscription",
                    focused,
                    false
                ),
                false
            ),
            Some(Kind::Notification)
        );
        assert_eq!(
            signal_kind(&m("noreply@verisure.se", "Larmet", focused, false), false),
            Some(Kind::Notification)
        );
        // A person at an ordinary domain stays open for the agent or AI.
        assert_eq!(
            signal_kind(&m("anna@mail.se", "Hej", focused, false), false),
            None
        );
    }

    #[test]
    fn kind_names_parse_plurals_and_synonyms() {
        assert_eq!(Kind::parse("Commercials"), Some(Kind::Promotion));
        assert_eq!(Kind::parse("invoices"), Some(Kind::Receipt));
        assert_eq!(Kind::parse("weather"), None);
    }
}
