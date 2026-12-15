//! `pidge ai`: the optional AI key pidge uses for sorting mail and checking
//! sends, configured through Ailloy (shared with rigg, mdeck, cosq).

use anyhow::Result;

use ailloy::config::Config;
use ailloy::config_tui;

use crate::cli::AiCommands;

/// The capabilities pidge asks Ailloy for: `eval` (typed judgements).
const CAPS: &[&str] = &["eval"];

pub async fn run(cmd: Option<AiCommands>) -> Result<()> {
    match cmd {
        None | Some(AiCommands::Status) => config_tui::print_ai_status("pidge", CAPS),
        Some(AiCommands::Test { message }) => test(message).await,
        Some(AiCommands::Enable) => config_tui::enable_ai("pidge"),
        Some(AiCommands::Disable) => config_tui::disable_ai("pidge"),
        Some(AiCommands::Config) => {
            let mut config = Config::load_global()?;
            config_tui::run_interactive_config(&mut config, CAPS).await?;
            Ok(())
        }
    }
}

/// The user's AI client, when they set one up for pidge.
pub fn client() -> Option<ailloy::Client> {
    if !config_tui::is_ai_active("pidge") {
        return None;
    }
    ailloy::Client::for_capability("eval").ok()
}

/// The user's chat model, which reads receipts, when there is one.
pub fn chat_client() -> Option<ailloy::Client> {
    if !config_tui::is_ai_active("pidge") {
        return None;
    }
    ailloy::Client::for_capability("chat").ok()
}

/// Asks the eval model pidge uses one question about `message` (or a made-up
/// receipt) and prints the answer and the node that gave it, so a failover
/// to a fallback node shows.
async fn test(message: Option<String>) -> Result<()> {
    let Some(client) = client() else {
        anyhow::bail!(
            "AI is not set up for pidge: run `pidge ai config` (a TypeSafe or Microsoft-Decision node for eval), then `pidge ai enable`"
        );
    };
    let text = message.unwrap_or_else(|| {
        "Kvitto: tack för ditt köp, 948 kr har dragits från ditt kort.".to_string()
    });
    let mut questions = ailloy::Questions::new();
    questions.insert(
        "receipt".into(),
        ailloy::Question::yes_no("Is this e-mail (`email`) a receipt or an invoice?"),
    );
    let resp = client
        .eval(serde_json::json!({ "email": text }), &questions)
        .await?;
    let node = client
        .served_node()
        .map(|(id, _)| id.to_string())
        .unwrap_or_else(|| resp.model.clone());
    match resp.answers.get("receipt") {
        Some(ailloy::Answer::YesNo { probability }) => {
            println!("{node}: a receipt with probability {probability:.2}")
        }
        other => println!("{node}: {other:?}"),
    }
    Ok(())
}
