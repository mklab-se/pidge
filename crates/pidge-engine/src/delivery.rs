//! Parcels: where a delivery mail says one is, and which mails are about
//! the same one. Words in Swedish and English, no model.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use pidge_core::provider::MailItem;
use pidge_store::Stored;
use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// Ordered: the shop has confirmed it, nothing has been sent yet.
    Ordered,
    OnItsWay,
    OutForDelivery,
    ToCollect,
    Delivered,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ordered => "ordered",
            Status::OnItsWay => "on_its_way",
            Status::OutForDelivery => "out_for_delivery",
            Status::ToCollect => "to_collect",
            Status::Delivered => "delivered",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Status::Ordered => "ordered, not sent yet",
            Status::OnItsWay => "on its way",
            Status::OutForDelivery => "out for delivery",
            Status::ToCollect => "to collect",
            Status::Delivered => "delivered",
        }
    }
}

const CARRIERS: &[&str] = &[
    "postnord",
    "dhl",
    "fedex",
    "ups.com",
    "bring.",
    "budbee",
    "instabox",
    "instabee",
    "earlybird",
    "schenker",
    "airmee",
    "gls-",
    "dpd.",
    "hermes",
    "royalmail",
    "usps",
    "posten.",
];

const PARCEL_WORDS: &[&str] = &[
    "paket",
    "package",
    "parcel",
    "försändelse",
    "shipment",
    "sändning",
    "order",
    "beställning",
    "leverans",
    "delivery",
    "köp",
    "purchase",
];

const DELIVERED: &[&str] = &[
    "levererad",
    "levererat",
    "har levererats",
    "delivered",
    "utlämnad",
    "utlämnat",
    "uthämtat",
    // Picked up by the user (UPS My Choice: "Parcel Has Been Collected").
    "has been collected",
    "was collected",
    "picked up by you",
    "har hämtats",
    "är hämtat",
    "hämtades",
];
/// Not (yet) delivered, though the word is there.
const NOT_DELIVERED: &[&str] = &[
    "kommer att levereras",
    "ska levereras",
    "blir levererad",
    "will be delivered",
    "to be delivered",
    "being delivered",
    "could not be delivered",
    "couldn't be delivered",
    "not be delivered",
    "not delivered",
    "failed",
    "kunde inte",
    "inte levererat",
    "inte levererad",
    "inte levererats",
    "ej levererad",
    "ej levererat",
    "misslyckad",
    "attempted",
];
const TO_COLLECT: &[&str] = &[
    "ombud",
    "framme hos",
    "är framme",
    "att hämta",
    "kan hämtas",
    "redo att hämtas",
    "klart att hämta",
    "hämta ditt paket",
    "hämta din",
    "redo för upphämtning",
    "klar för upphämtning",
    "ready for pickup",
    "ready to collect",
    "ready for collection",
    "pick up your",
];
const OUT: &[&str] = &[
    "ute för leverans",
    "ute för utkörning",
    "levereras idag",
    "levereras i dag",
    "kommer idag",
    "out for delivery",
    "arriving today",
];
const ON_ITS_WAY: &[&str] = &[
    "på väg",
    "är skickad",
    "är skickat",
    "har skickats",
    "har skickat",
    "skickats",
    "has been sent",
    "shipped",
    "on its way",
    "on the way",
    "dispatched",
    "in transit",
    "kommande leverans",
    "spåra din",
    "spåra ditt",
    "track your",
    "information om din leverans",
    "estimated delivery",
];
const NOT_A_PARCEL: &[&str] = &[
    "fri leverans",
    "fri frakt",
    "free delivery",
    "free shipping",
    "% ",
    "undelivered",
    "delivery status notification",
    "mail delivery",
    "faktura",
    "invoice",
    "kvitto",
    "receipt",
];

fn has(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| text.contains(w))
}

fn stage(text: &str) -> Option<Status> {
    if has(text, TO_COLLECT) {
        Some(Status::ToCollect)
    } else if has(text, OUT) {
        Some(Status::OutForDelivery)
    } else if has(text, DELIVERED) && !has(text, NOT_DELIVERED) {
        Some(Status::Delivered)
    } else if has(text, ON_ITS_WAY) || has(text, NOT_DELIVERED) {
        Some(Status::OnItsWay)
    } else {
        None
    }
}

/// Sent by a carrier itself, not by a shop.
pub fn from_carrier(m: &MailItem) -> bool {
    let domain = m
        .from
        .address
        .rsplit('@')
        .next()
        .unwrap_or("")
        .to_lowercase();
    has(&format!("{domain}."), CARRIERS)
}

/// Where the parcel is, when the mail is about one: the subject decides.
pub fn status(m: &MailItem) -> Option<Status> {
    let subject = m.subject.to_lowercase();
    if has(&subject, NOT_A_PARCEL) {
        return None;
    }
    let carrier = from_carrier(m);
    if (carrier || has(&subject, PARCEL_WORDS))
        && let Some(s) = stage(&subject)
    {
        return Some(s);
    }
    // "Levererad: ..." as shops put it, first in the subject.
    if subject.starts_with("levererad:") || subject.starts_with("delivered:") {
        return Some(Status::Delivered);
    }
    (carrier && has(&subject, PARCEL_WORDS)).then_some(Status::OnItsWay)
}

static NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"#\s?\d{3,}|\b[A-Z]{0,4}\d{6,}[A-Z]{0,3}\b").expect("valid"));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("[\"\u{201D}\u{201C}\u{2019}]([^\"\u{201D}\u{201C}\u{2019}]{3,40})").expect("valid")
});

/// What the mails about one parcel share: its number, what is in it, or the
/// conversation.
fn key(s: &Stored) -> String {
    let i = &s.item;
    let sender = i.from.address.rsplit('@').next().unwrap_or("");
    if let Some(m) = NUMBER.find(&i.subject).or_else(|| NUMBER.find(&i.preview)) {
        return m.as_str().replace(['#', ' '], "");
    }
    if let Some(c) = QUOTED.captures(&i.subject) {
        let what: String = c[1].chars().take(14).collect();
        return format!("{sender}|{}", what.to_lowercase());
    }
    format!("{sender}|{}", i.thread_id)
}

/// One parcel: its latest mail says where it is.
pub struct Parcel<'a> {
    pub status: Status,
    /// Newest first.
    pub mails: Vec<&'a Stored>,
}

/// The parcels among some mail, undelivered first, newest first.
pub fn parcels(items: &[Stored]) -> Vec<Parcel<'_>> {
    let mut by: BTreeMap<String, Vec<&Stored>> = BTreeMap::new();
    for s in items {
        if status(&s.item).is_some() {
            by.entry(key(s)).or_default().push(s);
        }
    }
    let mut out: Vec<Parcel<'_>> = by
        .into_values()
        .filter_map(|mut mails| {
            mails.sort_by_key(|s| std::cmp::Reverse(s.item.received_at));
            let status = status(&mails[0].item)?;
            Some(Parcel { status, mails })
        })
        .collect();
    out.sort_by_key(|p| {
        (
            p.status == Status::Delivered,
            std::cmp::Reverse(p.mails[0].item.received_at),
        )
    });
    out
}

/// Read new delivery mail ahead, in the background, so that "where are my
/// parcels?" answers from the index. Servers only: the CLI reads when asked.
pub async fn read_ahead(user: &std::sync::Arc<crate::ctx::User>) {
    if user.frontend() == crate::ctx::Frontend::Cli {
        return;
    }
    let Ok(recent) = user.store.query(&pidge_store::Filter {
        since: Some(chrono::Utc::now() - chrono::Duration::days(21)),
        kinds: vec!["delivery".into()],
        limit: Some(60),
        ..Default::default()
    }) else {
        return;
    };
    let mut read = 0;
    for s in recent {
        if read == 10 {
            break;
        }
        if status(&s.item).is_none()
            || matches!(
                user.store
                    .get_body::<serde_json::Value>(&s.item.account, &s.item.id),
                Ok(Some(_))
            )
        {
            continue;
        }
        read += 1;
        let _ = user.message(&s.item.account, &s.item.id).await;
    }
}

/// Mail confirming an order: the parcel's first news, before it is sent.
const ORDER_WORDS: &[&str] = &[
    "orderbekräftelse",
    "order confirmation",
    "order confirmed",
    "bekräftelse på din beställning",
    "tack för din beställning",
    "tack för din order",
    "tack för ditt köp",
    "vi har tagit emot din beställning",
    "din beställning är mottagen",
    "thank you for your order",
    "thanks for your order",
    "thank you for your purchase",
    "we've received your order",
    "we have received your order",
    "your order has been received",
    "your order is confirmed",
];

/// Orders that never become a parcel: food, tables, tickets, trips.
const NOT_SHIPPED: &[&str] = &[
    "qopla",
    "foodora",
    "wolt",
    "ubereats",
    "uber eats",
    "bolt food",
    "restaurang",
    "restaurant",
    "pizzeria",
    "takeaway",
    "take away",
    "avhämtning",
    "bordsbokning",
    "biljett",
    "ticket",
    "e-ticket",
    "bokning",
    "booking",
    "reservation",
    "hotel",
    "hotell",
    "flight",
    "flyg",
    "teater",
    "theatre",
    "kulturhus",
    "konsert",
    "concert",
    "museum",
    "museet",
];

/// Does this mail confirm an order (not an invoice, not a shipment, not a
/// meal or a ticket)?
pub fn order_confirmation(m: &MailItem) -> bool {
    let subject = m.subject.to_lowercase();
    let from = format!("{} {}", m.from.name, m.from.address).to_lowercase();
    has(&subject, ORDER_WORDS)
        && !has(
            &subject,
            &["faktura", "invoice", "fri frakt", "free shipping"],
        )
        && !has(&subject, NOT_SHIPPED)
        && !has(&from, NOT_SHIPPED)
        && status(m).is_none()
}

/// After this many days without news a parcel has usually come.
pub const QUIET_DAYS: i64 = 14;
/// An order without news of its parcel for this long has come, or never will.
pub const ORDER_QUIET_DAYS: i64 = 10;
/// Days past the expected delivery after which a parcel without news has
/// most likely come.
pub const PAST_EXPECTED_DAYS: i64 = 2;

/// A tracking link without what only tracks the reader (utm_, WT., ...):
/// what is left identifies the parcel. Long links are cut to their address.
pub fn short_link(link: &str) -> String {
    const KEEP: &[&str] = &[
        "track", "trk", "num", "id", "order", "shipment", "parcel", "kolli", "code", "ref",
    ];
    let Ok(mut url) = url::Url::parse(link) else {
        return link.chars().take(160).collect();
    };
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| {
            let k = k.to_lowercase();
            !k.starts_with("utm") && !k.starts_with("wt.") && KEEP.iter().any(|w| k.contains(w))
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if kept.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut().clear().extend_pairs(kept);
    }
    url.set_fragment(None);
    let out = url.to_string();
    if out.chars().count() > 160 {
        format!(
            "{}://{}{}",
            url.scheme(),
            url.host_str().unwrap_or(""),
            url.path().chars().take(60).collect::<String>()
        )
    } else {
        out
    }
}

// ---- what the mail itself says ----------------------------------------------

/// What a delivery mail's text tells: who carries it, its number, when it
/// is expected and where to follow it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    pub carrier: Option<&'static str>,
    pub tracking: Option<String>,
    pub expected: Option<pidge_store::Happening>,
    pub link: Option<String>,
}

impl Details {
    /// Fill what is missing from an older mail about the same parcel.
    pub fn or(mut self, older: &Details) -> Details {
        self.carrier = self.carrier.or(older.carrier);
        if self.tracking.is_none() {
            self.tracking.clone_from(&older.tracking);
        }
        if self.expected.is_none() {
            self.expected.clone_from(&older.expected);
        }
        if self.link.is_none() {
            self.link.clone_from(&older.link);
        }
        self
    }
}

/// Carriers by what their mail or text says, with the name to show.
const CARRIER_NAMES: &[(&str, &str)] = &[
    ("postnord", "PostNord"),
    ("dhl", "DHL"),
    ("fedex", "FedEx"),
    ("ups", "UPS"),
    ("bring", "Bring"),
    ("budbee", "Budbee"),
    ("instabox", "Instabox"),
    ("instabee", "Instabox"),
    ("early bird", "Early Bird"),
    ("earlybird", "Early Bird"),
    ("schenker", "DB Schenker"),
    ("airmee", "Airmee"),
    ("gls", "GLS"),
    ("dpd", "DPD"),
    ("best transport", "Best Transport"),
    ("hermes", "Hermes"),
    ("royal mail", "Royal Mail"),
    ("usps", "USPS"),
];

static LABELLED_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:spårningsnummer|spårningsid|spårningskod|sändningsnummer|sändnings-id|kollinummer|kolli-id|kollinr|försändelse-?id|försändelsenummer|paketnummer|tracking\s*(?:number|no\.?|id|code|#)|shipment\s*(?:number|id)|waybill)\s*[:#]?\s*([A-Z0-9][A-Z0-9-]{7,34})",
    )
    .expect("valid")
});
static UPS_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b1Z[0-9A-Z]{16}\b").expect("valid"));
/// The postal standard: two letters, nine digits, two letters (RR123456789SE).
static POSTAL_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Z]{2}\d{9}[A-Z]{2}\b").expect("valid"));
static LONG_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b\d{10,22}\b").expect("valid"));
static EXPECTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)beräknad leverans|beräknat leveransdatum|förväntad leverans|leveransdatum|levereras|leverans mellan|kommer fram|estimated delivery|expected delivery|scheduled delivery|delivery date|arriving|arrives|will be delivered",
    )
    .expect("valid")
});
static TRACK_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)https?://[^\s)>\]]*(?:track|spar|spår|tracking)[^\s)>\]]*").expect("valid")
});

fn carrier_in(text: &str) -> Option<&'static str> {
    let lower = text.to_lowercase();
    // A short name counts as a word of its own ("ups", not "groups").
    let word = |w: &str| {
        lower.match_indices(w).any(|(i, _)| {
            let before = lower[..i].chars().next_back();
            let after = lower[i + w.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
    };
    CARRIER_NAMES
        .iter()
        .find(|(w, _)| {
            if w.len() <= 4 {
                word(w)
            } else {
                lower.contains(w)
            }
        })
        .map(|(_, name)| *name)
}

/// Read what a delivery mail says. `text` is its subject and body.
pub fn details(
    from: &str,
    text: &str,
    received: chrono::DateTime<chrono::Utc>,
    tz: chrono_tz::Tz,
) -> Details {
    let domain = from.rsplit('@').next().unwrap_or("");
    let carrier = carrier_in(&domain.replace('.', " ")).or_else(|| carrier_in(text));
    let tracking = LABELLED_NUMBER
        .captures(text)
        .map(|c| c[1].to_string())
        .filter(|n| n.chars().any(|c| c.is_ascii_digit()))
        .or_else(|| UPS_NUMBER.find(text).map(|m| m.as_str().to_string()))
        .or_else(|| POSTAL_NUMBER.find(text).map(|m| m.as_str().to_string()))
        .or_else(|| {
            // A bare long number counts only in a carrier's own mail.
            carrier_in(&domain.replace('.', " "))
                .and_then(|_| LONG_NUMBER.find(text).map(|m| m.as_str().to_string()))
        });
    let expected = EXPECTED.find_iter(text).find_map(|m| {
        let end = text[m.end()..]
            .char_indices()
            .nth(140)
            .map_or(text.len(), |(i, _)| m.end() + i);
        crate::dates::find(&text[m.start()..end], received, tz)
            .into_iter()
            .next()
            .map(|f| f.when)
    });
    let link = TRACK_LINK
        .find(text)
        .map(|m| m.as_str().trim_end_matches(['.', ',']).to_string());
    Details {
        carrier,
        tracking,
        expected,
        link,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tests::mail;
    use pidge_core::provider::BulkHint;

    fn at(from: &str, subject: &str) -> Option<Status> {
        status(&mail("1", from, subject, BulkHint::Focused, false, 1))
    }

    #[test]
    fn meals_and_tickets_are_no_parcels_on_their_way() {
        let order = |from: &str, subject: &str| {
            order_confirmation(&mail("1", from, subject, BulkHint::Focused, false, 1))
        };
        assert!(order("order@shop.example", "Orderbekräftelse #10442"));
        assert!(!order(
            "noreply@qopla.com",
            "qopla - Orderbekräftelse Il Ponte Cugino Italiano"
        ));
        assert!(!order(
            "info@example.com",
            "Tack för din beställning: biljett"
        ));
        assert!(!order(
            "info@example.com",
            "Orderbekräftelse - Stadsteatern"
        ));
    }

    #[test]
    fn real_subjects_say_where_the_parcel_is() {
        for (from, subject, want) in [
            (
                "no@dhl.se",
                "Your parcel will be delivered tomorrow",
                Status::OnItsWay,
            ),
            (
                "no@dhl.se",
                "Your parcel could not be delivered",
                Status::OnItsWay,
            ),
            (
                "no@postnord.se",
                "Ditt paket är framme hos ditt ombud",
                Status::ToCollect,
            ),
            (
                "e@fedex.com",
                "Vi har tagit emot din begäran om att behålla din försändelse för upphämtning 123456789012",
                Status::OnItsWay,
            ),
            (
                "a@anker.com",
                "Ditt paket har redan skickats.",
                Status::OnItsWay,
            ),
            (
                "h@socks.example.com",
                "Yay! Your order has been sent!",
                Status::OnItsWay,
            ),
            (
                "service@paypal.se",
                "Mer information om din leverans",
                Status::OnItsWay,
            ),
            (
                "hej@shop.no",
                "Din beställning är skickad",
                Status::OnItsWay,
            ),
            (
                "no@bring.com",
                "Kommande leverans från Exempelbutiken",
                Status::OnItsWay,
            ),
            (
                "t@fedex.com",
                "Din försändelse är på väg 123456789012",
                Status::OnItsWay,
            ),
            (
                "a@amazon.se",
                "Levererad: \u{201D}Exempel laddare,...\u{201D}",
                Status::Delivered,
            ),
            (
                "a@amazon.se",
                "Ute för leverans: \u{201D}Exempel BDXL-1\" och 1 mer objekt",
                Status::OutForDelivery,
            ),
            (
                "g@shop.se",
                "En försändelse för order #1234 är på väg",
                Status::OnItsWay,
            ),
            (
                "no@postnord.se",
                "Ditt paket finns att hämta",
                Status::ToCollect,
            ),
            (
                "t@fedex.com",
                "Your package has been delivered",
                Status::Delivered,
            ),
        ] {
            let got = at(from, subject);
            // "Ute för leverans:" names the goods, not the parcel: the
            // delivery word is in the phrase itself.
            assert_eq!(got, Some(want), "{subject}");
        }
    }

    #[test]
    fn offers_and_bounces_are_not_parcels() {
        for (from, subject) in [
            ("a@shop.se", "Din faktura för beställning 1234 har skickats"),
            (
                "noreply@food.example.com",
                "Maten är redo för upphämtning Exempelkrogen",
            ),
            (
                "no@gifts.example.com",
                "Your order #AB1234567 is being processed!",
            ),
            ("news@shop.se", "Fri leverans hela helgen"),
            ("mailer-daemon@x.se", "Mail Delivery Subsystem: undelivered"),
            ("anna@x.se", "Är du på väg?"),
            ("t@fedex.com", "FedEx-kontoverifiering"),
        ] {
            assert_eq!(at(from, subject), None, "{subject}");
        }
    }

    #[test]
    fn details_find_number_carrier_and_time() {
        let tz = chrono_tz::Europe::Stockholm;
        let at = chrono::DateTime::parse_from_rfc3339("2026-11-24T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let d = details(
            "noreply@fedex.com",
            "Din försändelse är på väg\nSpårningsnummer: 123456789012\nBeräknad leverans: 26 november 09:50-13:50\nhttps://www.fedex.com/fedextrack/?trknbr=123456789012",
            at,
            tz,
        );
        assert_eq!(d.carrier, Some("FedEx"));
        assert_eq!(d.tracking.as_deref(), Some("123456789012"));
        let when = d.expected.expect("a time");
        assert_eq!(crate::dates::words(&when, tz), "Thu 26 Nov 09:50-13:50");
        assert!(d.link.unwrap().contains("fedextrack"));

        let ups = details(
            "shop@example.com",
            "Skickat med UPS. For parcel: 1Z999AA10123456784",
            at,
            tz,
        );
        assert_eq!(ups.carrier, Some("UPS"));
        assert_eq!(ups.tracking.as_deref(), Some("1Z999AA10123456784"));

        // A shop's order number is not a tracking number.
        let shop = details(
            "order@shop.example.com",
            "Order 1234567890 is on its way",
            at,
            tz,
        );
        assert_eq!(shop.tracking, None);
    }

    #[test]
    fn collected_means_here_and_orders_are_seen() {
        assert_eq!(
            at(
                "mcinfo@ups.com",
                "UPS My Choice - Parcel Has Been Collected"
            ),
            Some(Status::Delivered)
        );
        assert_eq!(
            at(
                "mcinfo@ups.com",
                "UPS My Choice - Parcel Ready for Collection"
            ),
            Some(Status::ToCollect)
        );
        let order = mail(
            "o1",
            "order@shop.example.com",
            "Orderbekräftelse",
            BulkHint::Focused,
            false,
            1,
        );
        assert!(order_confirmation(&order));
        let invoice = mail(
            "o2",
            "order@shop.example.com",
            "Faktura för din beställning",
            BulkHint::Focused,
            false,
            1,
        );
        assert!(!order_confirmation(&invoice));
    }

    #[test]
    fn tracking_links_lose_what_only_tracks_the_reader() {
        assert_eq!(
            short_link(
                "https://www.ups.com/track?loc=en_SE&Requester=SBN&tracknum=1Z47215E0418286011&AgreeToTermsAndConditions=yes&WT.z_eCTAid=ct1&WT.z_edatesent=12012026"
            ),
            "https://www.ups.com/track?tracknum=1Z47215E0418286011"
        );
        let long = format!("https://shop.example.com/progress?{}", "x=1&".repeat(80));
        assert_eq!(short_link(&long), "https://shop.example.com/progress");
    }
}
