//! Cards (MCP Apps, `io.modelcontextprotocol/ui`): a small view the user's
//! program draws next to an answer, with buttons. The server builds what a
//! card shows from the answer, never the model; the answer's text stays
//! complete for programs that draw none.
//!
//! What a card needs travels in the result's `_meta` (meant for the view,
//! not the model). A button that is the user's own yes carries a single-use
//! token for `pidge_card`, a tool only the view may call: the host keeps it
//! out of the model's list.

use serde_json::{Value, json};

use crate::registry::{Ask, Output};

/// The one view every card is drawn with.
pub const URI: &str = "ui://pidge/card";
/// Its type, as the extension requires.
pub const MIME: &str = "text/html;profile=mcp-app";
/// The extension's name in capabilities.
pub const EXTENSION: &str = "io.modelcontextprotocol/ui";
/// Where a result carries its card.
pub const META_KEY: &str = "se.mklab.pidge/card";
/// The `intent` the card gives its own calls, so that what the user did there
/// can be told to their agent.
pub const CARD_INTENT: &str = "pressed in the pidge card";
/// How long the agent's next answer may still tell what was pressed.
pub const TOLD_MINUTES: i64 = 6 * 60;

/// The tool behind a card's yes and no buttons.
pub const PRESS_TOOL: &str = "pidge_card";

/// The tools whose answers come with a card.
pub const TOOLS: &[&str] = &[
    "mail_inbox",
    "mail_act",
    "mail_draft",
    "mail_send",
    "calendar_act",
];

/// The view, with this pidge's version in it.
pub fn html() -> String {
    include_str!("card.html").replace("__VERSION__", env!("CARGO_PKG_VERSION"))
}

/// A button that is the user's own answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Press {
    pub token: String,
    pub message: String,
    pub yes: String,
    pub no: Option<String>,
    /// A few words for the log of what the user did.
    pub about: String,
}

/// What the card for an answer shows, or `None` for none.
pub fn card(tool: &str, out: &Output, press: Option<&Press>) -> Option<Value> {
    let press_json = press.map(|p| {
        json!({
            "token": p.token,
            "message": p.message,
            "yes": p.yes,
            "no": p.no,
            "about": p.about,
        })
    });
    let deck = match tool {
        "mail_inbox" => out.data.get("groups").map(|_| out.data.clone()),
        "mail_act" => out.data.get("deck").cloned(),
        _ => None,
    };
    if let Some(d) = deck {
        return Some(json!({ "kind": "deck", "data": d, "press": press_json }));
    }
    if tool == "mail_draft" && out.data.get("body").is_some() {
        return Some(json!({ "kind": "draft", "data": out.data, "press": press_json }));
    }
    press_json.map(|p| json!({ "kind": "ask", "press": p }))
}

/// The yes button for a question the operation put ([`Ask`]).
pub fn press_for(token: String, ask: &Ask) -> Press {
    Press {
        token,
        message: ask.message.clone(),
        yes: ask.yes.clone(),
        no: Some(if ask.on_no.is_some() {
            "Don't".into()
        } else {
            "No".into()
        }),
        about: ask.tool.clone(),
    }
}

/// The question a draft's Send button answers: sending it, as it is now.
pub fn send_ask(out: &Output) -> Option<Ask> {
    let draft = out.data.get("draft")?.as_str()?;
    out.data.get("body")?;
    let to = out
        .data
        .get("to")
        .and_then(Value::as_array)
        .is_some_and(|l| !l.is_empty());
    if !to {
        return None;
    }
    Some(Ask {
        message: format!("Send draft {draft}?"),
        yes: "Send".into(),
        tool: "mail_send".into(),
        input: json!({ "draft": draft }),
        on_no: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_draws_mail_as_text_only() {
        let html = html();
        assert!(!html.contains("innerHTML"));
        assert!(!html.contains("insertAdjacentHTML"));
        assert!(!html.contains("eval("));
        assert!(!html.contains("http://") && !html.contains("https://"));
        assert!(!html.contains("__VERSION__"));
        assert!(!html.contains('\u{2014}'));
        assert!(html.contains(CARD_INTENT), "the card names its own calls");
    }

    #[test]
    fn a_draft_with_recipients_gets_a_send_button() {
        let out = Output::new(
            "Draft d4",
            json!({ "draft": "d4", "to": [{"address": "a@b.se"}], "body": "Hej", "subject": "x" }),
        );
        let ask = send_ask(&out).unwrap();
        assert_eq!(ask.tool, "mail_send");
        assert_eq!(ask.input, json!({ "draft": "d4" }));
        let press = press_for("t".into(), &ask);
        let c = card("mail_draft", &out, Some(&press)).unwrap();
        assert_eq!(c["kind"], "draft");
        assert_eq!(c["press"]["yes"], "Send");
        let none = Output::new(
            "Draft d5",
            json!({ "draft": "d5", "to": [], "body": "Hej" }),
        );
        assert!(send_ask(&none).is_none());
    }
}
