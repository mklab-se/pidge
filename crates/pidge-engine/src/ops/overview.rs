//! `overview`: where things stand, in one read-only answer. What waits for
//! the user, what they wait for from others, what is coming, parcels and
//! orders, flagged mail. Made for morning briefs and for always-on agents
//! that look in on their own (background checks): it changes nothing and
//! marks nothing seen.

use std::collections::HashSet;
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use pidge_core::ResponseStatus;
use pidge_core::provider::Folder;
use pidge_store::{Filter, Stored};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::classify::ASKS;
use crate::ctx::User;
use crate::delivery::{ORDER_QUIET_DAYS, QUIET_DAYS, Status};
use crate::error::OpResult;
use crate::ops::{item_json, item_line};
use crate::registry::{Meta, OpDef, Output, op};
use crate::{render, sync};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct OverviewInput {
    /// How many days ahead "coming up" looks (default 7, at most 30).
    pub days: Option<u32>,
    /// One of the user's mailboxes; all when absent.
    pub account: Option<String>,
}

pub fn overview() -> OpDef {
    op(
        Meta {
            name: "overview",
            cli: &["overview"],
            summary: "Where things stand: what waits for the user, what they wait for, what is coming",
            description: "Where things stand, in one call: mail waiting for the user's answer and \
unanswered invitations; the user's own mail still waiting for an answer from others; what is \
coming up (the calendar and times found in mail, with clashes); parcels and orders on their way; \
flagged mail; what is new. For \"what needs me?\", a morning brief, \"what am I waiting for?\" and \
background checks by an agent that looks in on its own: use it instead of reading the sent folder, \
the calendar and many mails one by one. Read-only: it changes nothing and marks nothing seen. Each \
item has its id for mail_read, mail_draft and mail_act.",
            positional: &[],
            read_only: true,
        },
        run,
    )
}

/// How far back mail counts as current.
const RECENT_DAYS: i64 = 21;
/// The user's own mail is "waiting" once it is this old without an answer.
const WAIT_DAYS: i64 = 2;
/// Most lines per part.
const LINES: usize = 10;

async fn run(user: Arc<User>, input: OverviewInput) -> OpResult<Output> {
    let providers = user.scope(input.account.as_deref())?;
    let accounts: Vec<String> = providers.iter().map(|p| p.address().to_string()).collect();
    let report = sync::ensure(&user, &providers, sync::budget(&user)).await;
    let tz = user.tz().await;
    let now = Utc::now();
    let days = i64::from(input.days.unwrap_or(7).clamp(1, 30));
    let own: HashSet<String> = user.addresses().iter().map(|a| a.to_lowercase()).collect();
    let recent = user.store.query(&Filter {
        accounts: accounts.clone(),
        since: Some(now - Duration::days(RECENT_DAYS)),
        ..Default::default()
    })?;

    let mut text = String::new();
    for n in report.notes() {
        text.push_str(&format!("Note: {n}\n"));
    }
    let map = crate::ops::mail_read::inbox_map(&user, &accounts, None)?;
    text.push_str(map.text.lines().next().unwrap_or(""));
    text.push('\n');

    // ---- waiting for the user --------------------------------------------
    let mut waiting: Vec<&Stored> = recent
        .iter()
        .filter(|s| {
            s.item.folder == Folder::Inbox
                && s.class.reasons.iter().any(|r| ASKS.contains(&r.as_str()))
        })
        .collect();
    waiting.sort_by_key(|s| std::cmp::Reverse(s.item.received_at));
    let (events, cal_notes) =
        crate::ops::calendar::events_in(&user, &providers, now, now + Duration::days(30)).await;
    let invitations: Vec<&(String, pidge_core::Event)> = events
        .iter()
        .filter(|(_, e)| {
            !e.is_organizer
                && matches!(
                    e.response_status,
                    ResponseStatus::None | ResponseStatus::NotResponded
                )
        })
        .collect();
    text.push_str(&format!(
        "\nWaiting for the user ({} mails, {} invitations):\n",
        waiting.len(),
        invitations.len()
    ));
    for s in waiting.iter().take(LINES) {
        text.push_str(&format!("  {}\n", item_line(&user, s, tz, now, true)));
    }
    for (h, e) in invitations.iter().take(5) {
        text.push_str(&format!(
            "  invitation: {}\n",
            render::event_line(h, e, tz, accounts.len() > 1)
        ));
    }

    // ---- the user waiting for others -------------------------------------
    let open = waiting_on_others(&recent, &own, now);
    text.push_str(&format!(
        "\nThe user waits for an answer ({}):\n",
        open.len()
    ));
    for (s, to) in open.iter().take(LINES) {
        text.push_str(&format!(
            "  {} {} to {}: {} ({} days, no answer)\n",
            s.handle,
            render::local(s.item.received_at, tz),
            render::inline(to),
            render::one_line(&s.item.subject),
            (now - s.item.received_at).num_days()
        ));
    }

    // ---- coming up ---------------------------------------------------------
    let until = now + Duration::days(days);
    let soon: Vec<&(String, pidge_core::Event)> = events
        .iter()
        .filter(|(_, e)| {
            e.start.at < until
                && e.end.at > now
                && !(e.response_status == ResponseStatus::Declined && !e.is_organizer)
        })
        .collect();
    let mut from_mail: Vec<(&Stored, String)> = recent
        .iter()
        .filter(|s| {
            s.happening
                .as_ref()
                .is_some_and(|h| h.start < until && h.end.unwrap_or(h.start) >= now)
        })
        .filter_map(|s| crate::happenings::line(&user, s, tz, now).map(|l| (s, l)))
        .filter(|(_, l)| !l.contains("already booked"))
        .collect();
    from_mail.sort_by_key(|(s, _)| s.happening.as_ref().map(|h| h.start));
    text.push_str(&format!(
        "\nComing up in {days} days ({} in the calendar, {} found in mail and not in it):\n",
        soon.len(),
        from_mail.len()
    ));
    for (h, e) in soon.iter().take(15) {
        text.push_str(&format!(
            "  {}\n",
            render::event_line(h, e, tz, accounts.len() > 1)
        ));
    }
    for (s, line) in from_mail.iter().take(LINES) {
        text.push_str(&format!(
            "  {} {}: {} ({line})\n",
            s.handle,
            render::name_of(&s.item.from),
            render::one_line(&s.item.subject)
        ));
    }

    // ---- parcels and orders ----------------------------------------------
    let deliveries: Vec<Stored> = user
        .store
        .query(&Filter {
            accounts: accounts.clone(),
            since: Some(now - Duration::days(35)),
            kinds: vec!["delivery".into()],
            ..Default::default()
        })
        .unwrap_or_default();
    let parcels = crate::delivery::parcels(&deliveries);
    let quiet_since = now - Duration::days(QUIET_DAYS);
    let coming: Vec<_> = parcels
        .iter()
        .filter(|p| p.status != Status::Delivered && p.mails[0].item.received_at >= quiet_since)
        .collect();
    let orders: Vec<&Stored> = recent
        .iter()
        .filter(|o| crate::delivery::order_confirmation(&o.item))
        .filter(|o| o.item.received_at >= now - Duration::days(ORDER_QUIET_DAYS))
        .filter(|o| {
            let shop = domain(o);
            !parcels.iter().any(|p| {
                p.mails
                    .iter()
                    .any(|m| domain(m) == shop && m.item.received_at >= o.item.received_at)
            })
        })
        .collect();
    text.push_str(&format!(
        "\nParcels on their way ({}), orders not sent yet ({}):\n",
        coming.len(),
        orders.len()
    ));
    for p in coming.iter().take(LINES) {
        text.push_str(&crate::ops::inbox::parcel_line(&user, p, tz, now));
    }
    for o in orders.iter().take(5) {
        text.push_str(&format!(
            "  ordered, not sent yet: {}\n",
            item_line(&user, o, tz, now, false)
        ));
    }

    // ---- flagged ------------------------------------------------------------
    let mut flagged: Vec<&Stored> = recent
        .iter()
        .filter(|s| s.item.flagged && s.item.folder == Folder::Inbox)
        .collect();
    flagged.sort_by_key(|s| std::cmp::Reverse(s.item.received_at));
    if !flagged.is_empty() {
        text.push_str(&format!(
            "\nFlagged in the last {RECENT_DAYS} days ({}):\n",
            flagged.len()
        ));
        for s in flagged.iter().take(5) {
            text.push_str(&format!("  {}\n", item_line(&user, s, tz, now, false)));
        }
    }
    for n in cal_notes {
        text.push_str(&format!("Note: {n}\n"));
    }
    text.push_str(
        "\nRead-only: nothing was changed or marked seen. next: mail_read ids for detail; \
mail_draft to answer or to remind someone; calendar_act to add what is not in the calendar; \
mail_find kind=delivery for carriers, tracking numbers and links.",
    );

    let ids = |list: &[&Stored]| list.iter().map(|s| item_json(s)).collect::<Vec<Value>>();
    Ok(Output::new(
        text,
        json!({
            "inbox": map.data,
            "waiting_for_user": ids(&waiting[..waiting.len().min(LINES)]),
            "invitations": invitations.iter().map(|(h, e)| json!({ "id": h, "title": e.subject, "start": e.start.at })).collect::<Vec<_>>(),
            "waiting_on_others": open.iter().take(LINES).map(|(s, to)| json!({ "id": s.handle, "to": to, "subject": s.item.subject, "sent": s.item.received_at })).collect::<Vec<_>>(),
            "coming": soon.iter().map(|(h, e)| json!({ "id": h, "title": e.subject, "start": e.start.at, "end": e.end.at })).collect::<Vec<_>>(),
            "from_mail": from_mail.iter().map(|(s, l)| json!({ "id": s.handle, "subject": s.item.subject, "when": l })).collect::<Vec<_>>(),
            "parcels": coming.iter().map(|p| json!({ "status": p.status.as_str(), "messages": p.mails.iter().map(|m| m.handle.clone()).collect::<Vec<_>>() })).collect::<Vec<_>>(),
            "orders": ids(&orders),
            "flagged": ids(&flagged[..flagged.len().min(5)]),
        }),
    ))
}

fn domain(s: &Stored) -> String {
    s.item
        .from
        .address
        .rsplit('@')
        .next()
        .unwrap_or("")
        .to_lowercase()
}

/// The user's own mail to people that nobody has answered: the newest sent
/// message of each conversation, at least [`WAIT_DAYS`] old, with no mail
/// since in the conversation or from anyone it went to.
fn waiting_on_others<'a>(
    recent: &'a [Stored],
    own: &HashSet<String>,
    now: DateTime<Utc>,
) -> Vec<(&'a Stored, String)> {
    let mut sent: Vec<&Stored> = recent
        .iter()
        .filter(|s| s.item.folder == Folder::Sent)
        .collect();
    sent.sort_by_key(|s| std::cmp::Reverse(s.item.received_at));
    let mut seen_threads = HashSet::new();
    let mut out = Vec::new();
    for s in sent {
        if !seen_threads.insert(s.item.thread_id.clone()) {
            continue;
        }
        if s.item.received_at > now - Duration::days(WAIT_DAYS) {
            continue;
        }
        let people: Vec<String> = s
            .item
            .to
            .iter()
            .map(|p| p.address.to_lowercase())
            .filter(|a| !own.contains(a) && !crate::kinds::automated_sender(a))
            .collect();
        if people.is_empty() {
            continue;
        }
        let answered = recent.iter().any(|m| {
            m.item.received_at > s.item.received_at
                && m.item.folder != Folder::Sent
                && (m.item.thread_id == s.item.thread_id
                    || people.contains(&m.item.from.address.to_lowercase()))
        });
        if !answered {
            let names: Vec<String> = s.item.to.iter().map(render::name_of).collect();
            out.push((s, names.join(", ")));
        }
    }
    out
}
