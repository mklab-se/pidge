//! The MCP surface, shared by `pidge mcp serve` (stdio) and the hosted
//! server (HTTP): tools are the registry's operations, the instructions are
//! the playbooks. A [`UserSource`] says who is calling (the local user, or
//! the bearer identity the hosted server verified).

use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, CancelTaskParams, ClientCapabilities,
    ContentBlock, CreateTaskResult, ElicitRequest, ElicitRequestParams, ElicitResult,
    ElicitationAction, ElicitationSchema, GetSkillRequestParams, GetSkillResult, GetTaskParams,
    GetTaskResult, Implementation, InputRequest, InputRequests, InputRequiredResult, JsonObject,
    ListResourcesResult, ListSkillsResult, ListToolsResult, MetaObject, PaginatedRequestParams,
    ProtocolVersion, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, ResultType, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
    UpdateTaskParams,
};
use rmcp::service::RequestContext;
use rmcp::task_manager::{TaskManager, TaskOptions};
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use serde_json::Value;

use crate::ctx::User;
use serde::{Deserialize, Serialize};

use crate::activity::Client;
use crate::cards;
use crate::registry::{self, Ask, Asking, OpDef};
use crate::skills;

/// Work a client waits for as a task (MCP Tasks): one store for the
/// process, each task with the user it is for.
static TASKS: std::sync::LazyLock<TaskManager> = std::sync::LazyLock::new(TaskManager::new);
static TASK_OWNERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, String>>,
> = std::sync::LazyLock::new(Default::default);
/// How long a finished task's answer is kept.
const TASK_TTL_MS: u64 = 15 * 60 * 1000;

/// What a request's client can do beyond text.
#[derive(Debug, Clone, Copy, Default)]
struct Reach {
    asking: Asking,
    /// It draws cards (MCP Apps).
    cards: bool,
}

/// Who a call is for.
#[async_trait]
pub trait UserSource: Send + Sync + 'static {
    /// The caller's engine user, or a message for the harness.
    async fn user(&self, ctx: &RequestContext<RoleServer>) -> Result<Arc<User>, String>;

    /// The program calling, when the transport knows better than the MCP
    /// session does (a stateless HTTP request has no session).
    fn client(&self, _ctx: &RequestContext<RoleServer>) -> Option<crate::activity::Client> {
        None
    }

    /// One line per call for the operator's logs (no arguments, no content).
    fn log_call(&self, _tool: &str, _ctx: &RequestContext<RoleServer>, _ms: u64, _outcome: &str) {}
}

pub struct PidgeServer<S: UserSource> {
    source: Arc<S>,
    ops: Arc<Vec<OpDef>>,
    tools: Arc<Vec<Tool>>,
    instructions: String,
}

impl<S: UserSource> Clone for PidgeServer<S> {
    fn clone(&self) -> Self {
        Self {
            source: self.source.clone(),
            ops: self.ops.clone(),
            tools: self.tools.clone(),
            instructions: self.instructions.clone(),
        }
    }
}

fn tool_of(op: &OpDef) -> Tool {
    let mut schema: JsonObject = op.schema.as_object().cloned().unwrap_or_default();
    schema.remove("$schema");
    schema.remove("title");
    // pidge learns from what is asked: agents are to say it on every call.
    // A call without it still runs.
    let required = schema
        .entry("required")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(list) = required {
        list.push(Value::String("intent".into()));
    }
    let mut tool = Tool::new(op.name, op.description, Arc::new(schema));
    tool.annotations = Some(
        ToolAnnotations::new()
            .read_only(op.read_only)
            .destructive(false),
    );
    if cards::TOOLS.contains(&op.name) {
        tool.meta = Some(ui_meta(true, &["model", "app"]));
    }
    tool
}

/// A tool's MCP Apps metadata: drawn with the card, or (no card) only
/// callable from one.
fn ui_meta(card: bool, visibility: &[&str]) -> MetaObject {
    let ui = if card {
        serde_json::json!({ "resourceUri": cards::URI, "visibility": visibility })
    } else {
        serde_json::json!({ "visibility": visibility })
    };
    let Value::Object(map) = serde_json::json!({ "ui": ui }) else {
        unreachable!("an object")
    };
    MetaObject::from(map)
}

/// The tool behind a card's buttons. Only the card may call it: a client
/// that draws cards keeps it from the model.
fn press_tool() -> Tool {
    let Value::Object(schema) = serde_json::json!({
        "type": "object",
        "properties": {
            "token": { "type": "string", "description": "The button's token." },
            "answer": { "type": "string", "enum": ["yes", "no"] },
        },
        "required": ["token", "answer"],
    }) else {
        unreachable!("an object")
    };
    let mut tool = Tool::new(
        cards::PRESS_TOOL,
        "The user pressed a button in a pidge card. Called by the card only.",
        Arc::new(schema),
    );
    // No card of its own: it answers presses in cards that are already
    // drawn (a private tool with a card is refused by ChatGPT).
    tool.meta = Some(ui_meta(false, &["app"]));
    tool
}

/// Told with an answer the user sees as a card with a button: the card
/// already shows it and asks, so the agent repeating it reads as the same
/// thing twice, and its question goes stale the moment the button is pressed.
const CARD_WITH_BUTTON: &str = "The user sees this in a card with buttons right below your reply. \
Do not repeat what the card shows (no draft text, no headers) and do not ask the question the \
button asks: say at most one short line, such as that the draft is ready to send with the button.";

/// Told with an answer the user sees as a card without a button.
const CARD_SHOWN: &str = "The user sees this in a card right below your reply. Do not repeat \
what the card shows: add only what it does not say.";

/// Whether the client of a request draws cards.
fn draws_cards(context: &RequestContext<RoleServer>) -> bool {
    context
        .meta
        .client_capabilities()
        .or_else(|| context.client_capabilities())
        .and_then(|c| c.extensions)
        .is_some_and(|e| e.contains_key(cards::EXTENSION))
}

/// Whether the client of a request waits for tasks.
fn takes_tasks(context: &RequestContext<RoleServer>) -> bool {
    context
        .meta
        .client_capabilities()
        .or_else(|| context.client_capabilities())
        .is_some_and(|c| c.supports_tasks())
}

/// Calls that can take long enough to be a task: searching the whole
/// mailbox, reading an attachment (documents are converted), and reading
/// receipts.
fn long_running(name: &str, args: &Value) -> bool {
    match name {
        "mail_find" => args.get("everywhere").and_then(Value::as_bool) == Some(true),
        "mail_receipts" => args.get("save").is_none(),
        "mail_attachment" => args.get("mode").and_then(Value::as_str) != Some("save"),
        _ => false,
    }
}

/// A tool pidge does not have. Before 3.0 some had other names, and a client
/// may still hold the old list.
fn unknown_tool(name: &str) -> String {
    let now = match name {
        "mail_brief" | "mail_triage" => "mail_inbox",
        "mail_setup" | "accounts" => "settings",
        "calendar_event" | "calendar_respond" => "calendar_act",
        "intent" => "the intent field every tool takes",
        _ => return format!("unknown tool {name}"),
    };
    format!(
        "{name} is now {now}. The user should refresh the pidge connection in this app so that it sees the current tools."
    )
}

/// Who is calling, with what: what the request itself says, then the MCP
/// session, then the transport.
fn caller<S: UserSource>(source: &S, context: &RequestContext<RoleServer>) -> Option<Client> {
    let short = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    let mut client = context
        .client_info()
        // Without a session the library fills in its own name.
        .filter(|i| i.name != "rmcp")
        .map(|i| Client {
            name: short(&i.name, 100),
            version: short(&i.version, 50),
            ..Client::default()
        })
        .or_else(|| source.client(context))
        .unwrap_or_default();
    client.protocol = context
        .meta
        .protocol_version()
        .or_else(|| context.protocol_version())
        .map(|v| short(v.as_str(), 20));
    if let Some(caps) = context.client_capabilities() {
        client.can = caps
            .extensions
            .iter()
            .flatten()
            .map(|(name, _)| short(name, 60))
            .take(20)
            .collect();
        if takes_forms(&caps) {
            client.can.push("form".into());
        }
        if caps.elicitation.as_ref().is_some_and(|e| e.url.is_some()) {
            client.can.push("url".into());
        }
    }
    Some(client).filter(|c| *c != Client::default())
}

/// The client can put a form to the user. (An empty declaration means forms.)
fn takes_forms(caps: &ClientCapabilities) -> bool {
    caps.elicitation
        .as_ref()
        .is_some_and(|e| e.form.is_some() || e.url.is_none())
}

/// Whether a question can be put to the user in this request: the protocol
/// carries one without a session, and the client can show it.
fn asking_of(context: &RequestContext<RoleServer>) -> Asking {
    let new_enough = context
        .meta
        .protocol_version()
        .is_some_and(|v| v >= ProtocolVersion::V_2026_07_28);
    let shows = context
        .meta
        .client_capabilities()
        .is_some_and(|c| takes_forms(&c));
    if new_enough && shows {
        Asking::CanAsk
    } else {
        Asking::InChat
    }
}

/// A question under way, kept with the user it is put to.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Question {
    /// The tool whose call it belongs to.
    asked_in: String,
    ask: Ask,
}

const QUESTION: &str = "confirm";
const QUESTION_MINUTES: i64 = 15;

fn form(ask: &Ask) -> Result<ElicitationSchema, &'static str> {
    let yes = ask.yes.clone();
    ElicitationSchema::builder()
        .required_bool_with(QUESTION, |b| b.title(yes).with_default(true))
        .build()
}

fn said(text: impl Into<String>) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(text.into())])
}

impl<S: UserSource> PidgeServer<S> {
    pub fn new(source: S) -> Self {
        let ops = registry::all();
        let tools = ops.iter().map(tool_of).collect();
        Self {
            source: Arc::new(source),
            ops: Arc::new(ops),
            tools: Arc::new(tools),
            instructions: crate::playbooks::instructions(),
        }
    }

    pub fn source(&self) -> &S {
        &self.source
    }

    /// Run a tool for an already-known user.
    async fn run(
        &self,
        user: &Arc<User>,
        name: &str,
        args: Value,
        client: Option<&Client>,
        reach: Reach,
    ) -> CallToolResponse {
        let Some(op) = self.ops.iter().find(|o| o.name == name) else {
            return CallToolResult::error(vec![ContentBlock::text(unknown_tool(name))]).into();
        };
        // A card's Send button is for the draft as it was shown: a change
        // to the draft, or sending it otherwise, takes the button away.
        if matches!(name, "mail_draft" | "mail_send")
            && let Some(d) = args.get("draft").and_then(Value::as_str)
        {
            forget_press(user, d.trim());
        }
        match registry::run_from(user, op, args, client, reach.asking).await {
            Ok(out) => {
                if reach.asking == Asking::CanAsk
                    && let Some(ask) = out.ask.clone()
                    && let Some(question) = self.put(user, name, ask)
                {
                    return question.into();
                }
                let mut result = said(out.text.clone());
                if reach.cards && cards::TOOLS.contains(&name) {
                    let ask = out.ask.clone().or_else(|| {
                        (name == "mail_draft")
                            .then(|| cards::send_ask(&out))
                            .flatten()
                    });
                    let press = ask.and_then(|a| {
                        let token = keep_question(user, name, &a)?;
                        Some(cards::press_for(token, &a))
                    });
                    if let Some(card) = cards::card(name, &out, press.as_ref()) {
                        let mut meta = JsonObject::new();
                        meta.insert(cards::META_KEY.into(), card);
                        result.meta = Some(MetaObject::from(meta));
                        result.content.push(ContentBlock::text(if press.is_some() {
                            CARD_WITH_BUTTON
                        } else {
                            CARD_SHOWN
                        }));
                    }
                }
                result.into()
            }
            Err(e) => {
                CallToolResult::error(vec![ContentBlock::text(format!("Error: {}", e.full()))])
                    .into()
            }
        }
    }

    /// Put a question to the user. The state the client echoes is only a
    /// random name for it; the question stays here, with this user.
    fn put(&self, user: &Arc<User>, tool: &str, ask: Ask) -> Option<InputRequiredResult> {
        let schema = form(&ask).ok()?;
        let message = ask.message.clone();
        let id = keep_question(user, tool, &ask)?;
        let mut requests = InputRequests::new();
        requests.insert(
            QUESTION.into(),
            InputRequest::Elicitation(ElicitRequest::new(
                ElicitRequestParams::FormElicitationParams {
                    meta: None,
                    message,
                    requested_schema: schema,
                },
            )),
        );
        Some(InputRequiredResult::new(Some(requests), Some(id)))
    }

    /// The user's answer to a question.
    async fn answered(
        &self,
        user: &Arc<User>,
        name: &str,
        state: &str,
        answer: Option<&Value>,
        client: Option<&Client>,
    ) -> CallToolResult {
        let question = user
            .store
            .get_doc::<Question>("question", state)
            .ok()
            .flatten()
            .filter(|q| q.asked_in == name);
        let Some(Question { ask, .. }) = question else {
            return CallToolResult::error(vec![ContentBlock::text(
                "Error: that question is no longer open; make the call again",
            )]);
        };
        // One answer each.
        let _ = user.store.delete_doc("question", state);
        let answer = answer.and_then(|a| serde_json::from_value::<ElicitResult>(a.clone()).ok());
        let yes = answer.as_ref().is_some_and(|a| {
            a.action == ElicitationAction::Accept
                && a.content
                    .as_ref()
                    .and_then(|c| c.get(QUESTION))
                    .and_then(Value::as_bool)
                    == Some(true)
        });
        let no = answer
            .as_ref()
            .is_some_and(|a| a.action != ElicitationAction::Cancel);
        self.decide(user, ask, yes, no, client, "form").await
    }

    /// The user pressed a card's button.
    async fn pressed(
        &self,
        user: &Arc<User>,
        args: &Value,
        client: Option<&Client>,
    ) -> CallToolResult {
        let token = args.get("token").and_then(Value::as_str).unwrap_or("");
        let yes = args.get("answer").and_then(Value::as_str) == Some("yes");
        let question = (!token.is_empty())
            .then(|| {
                user.store
                    .get_doc::<Question>("question", token)
                    .ok()
                    .flatten()
            })
            .flatten();
        let Some(Question { ask, .. }) = question else {
            return CallToolResult::error(vec![ContentBlock::text(
                "This button is no longer valid: the draft changed or the question was answered. Ask again in the chat.",
            )]);
        };
        let _ = user.store.delete_doc("question", token);
        if let Some(d) = ask.input.get("draft").and_then(Value::as_str) {
            let _ = user.store.delete_doc("press-of", d);
        }
        let what = ask.yes.clone();
        let done = self.decide(user, ask, yes, !yes, client, "card").await;
        // The agent did not see the press: its next answer tells it.
        if done.is_error != Some(true) {
            let line = first_line(&done);
            let note = if yes {
                format!("In the pidge card the user pressed \"{what}\": {line} Do not do it again.")
            } else {
                format!("In the pidge card the user said no: {line}")
            };
            let _ = user.store.push_passing_note(&note, cards::TOLD_MINUTES);
        }
        done
    }

    /// Carry out the user's answer to a question.
    async fn decide(
        &self,
        user: &Arc<User>,
        ask: Ask,
        yes: bool,
        no: bool,
        client: Option<&Client>,
        how: &str,
    ) -> CallToolResult {
        let word = match (yes, no) {
            (true, _) => "yes",
            (_, true) => "no",
            _ => "none",
        };
        let line = crate::activity::ask_line(client, &ask.tool, word, how);
        user.record(line).await;
        let run = |input: Value, asking| {
            self.run(
                user,
                &ask.tool,
                input,
                client,
                Reach {
                    asking,
                    cards: false,
                },
            )
        };
        let done = match (yes, no, ask.on_no.clone()) {
            (true, _, _) => run(ask.input.clone(), Asking::Said).await,
            (_, true, Some(input)) => run(input, Asking::InChat).await,
            (_, true, None) => said("The user said no: nothing was done.").into(),
            _ => said(
                "The user did not answer the question: nothing was done. Do not try again unless they ask.",
            )
            .into(),
        };
        match done {
            CallToolResponse::Complete(mut r) if !yes && no && ask.on_no.is_some() => {
                r.content.insert(0, ContentBlock::text("The user said no."));
                r
            }
            CallToolResponse::Complete(r) => r,
            _ => said("Nothing was done."),
        }
    }
}

impl<S: UserSource> PidgeServer<S> {
    /// Run a long call as a task the client waits for, without cutting the
    /// slow part short.
    fn as_task(
        &self,
        user: Arc<User>,
        name: String,
        args: Value,
        client: Option<Client>,
        reach: Reach,
    ) -> CallToolResponse {
        let me = self.clone();
        let owner = user.key.clone();
        let task = TASKS.spawn(
            TaskOptions::new()
                .with_ttl_ms(TASK_TTL_MS)
                .with_poll_interval_ms(1_000),
            move |_ctx| {
                Box::pin(async move {
                    let response =
                        registry::patiently(me.run(&user, &name, args, client.as_ref(), reach))
                            .await;
                    Ok(match response {
                        CallToolResponse::Complete(r) => r,
                        _ => said("Nothing was done."),
                    })
                })
            },
        );
        if let Ok(mut owners) = TASK_OWNERS.lock() {
            owners.insert(task.task_id.clone(), owner);
        }
        CallToolResponse::Task(CreateTaskResult::new(task))
    }

    /// A task is only its own user's: another's is unknown.
    async fn own_task(
        &self,
        task_id: &str,
        context: &RequestContext<RoleServer>,
    ) -> Result<(), McpError> {
        let user = self
            .source
            .user(context)
            .await
            .map_err(|m| McpError::invalid_request(m, None))?;
        let owner = TASK_OWNERS
            .lock()
            .ok()
            .and_then(|o| o.get(task_id).cloned());
        if owner.as_deref() == Some(user.key.as_str()) {
            Ok(())
        } else {
            Err(McpError::invalid_params(
                format!("unknown task {task_id}"),
                None,
            ))
        }
    }
}

/// An answer's own first line (notes about earlier things come first).
fn first_line(r: &CallToolResult) -> String {
    r.content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .flat_map(|t| t.lines().map(str::to_string).collect::<Vec<_>>())
        .find(|l| !l.trim().is_empty() && !l.starts_with("Note: "))
        .unwrap_or_default()
}

/// Keep a question for the user's answer; its random name is the token.
fn keep_question(user: &Arc<User>, tool: &str, ask: &Ask) -> Option<String> {
    let id = format!("{:032x}", rand::random::<u128>());
    let until = chrono::Utc::now() + chrono::Duration::minutes(QUESTION_MINUTES);
    user.store
        .put_doc(
            "question",
            &id,
            &Question {
                asked_in: tool.to_string(),
                ask: ask.clone(),
            },
            Some(until),
        )
        .ok()?;
    if let Some(d) = ask.input.get("draft").and_then(Value::as_str) {
        forget_press(user, d);
        let _ = user.store.put_doc("press-of", d, &id, Some(until));
    }
    Some(id)
}

/// The draft's open button, if any, stops working.
fn forget_press(user: &User, draft: &str) {
    if let Ok(Some(token)) = user.store.get_doc::<String>("press-of", draft) {
        let _ = user.store.delete_doc("question", &token);
        let _ = user.store.delete_doc("press-of", draft);
    }
}

impl<S: UserSource> ServerHandler for PidgeServer<S> {
    fn get_info(&self) -> ServerConfig {
        let mut caps = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .enable_skills()
            .enable_tasks()
            .build();
        caps.extensions
            .get_or_insert_with(Default::default)
            .insert(cards::EXTENSION.to_string(), JsonObject::new());
        ServerConfig::new(caps)
            .with_server_info({
                let mut info = Implementation::new("pidge", env!("CARGO_PKG_VERSION"));
                info.title = Some("pidge".into());
                info.description = Some("The user's e-mail and calendar, for AI agents".into());
                info.website_url = Some("https://github.com/mklab-se/pidge".into());
                info
            })
            .with_protocol_version(ProtocolVersion::LATEST)
            .with_instructions(self.instructions.clone())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let start = Instant::now();
        let name = request.name.to_string();
        let client = caller(self.source.as_ref(), &context);
        let args = request.arguments.map(Value::Object).unwrap_or(Value::Null);
        let response = match self.source.user(&context).await {
            Ok(user) => match &request.request_state {
                Some(state) => {
                    let answer = request
                        .input_responses
                        .as_ref()
                        .and_then(|r| r.get(QUESTION));
                    self.answered(&user, &name, state, answer, client.as_ref())
                        .await
                        .into()
                }
                None if name == cards::PRESS_TOOL => {
                    self.pressed(&user, &args, client.as_ref()).await.into()
                }
                None => {
                    let reach = Reach {
                        asking: asking_of(&context),
                        cards: draws_cards(&context),
                    };
                    let from_card =
                        args.get("intent").and_then(Value::as_str) == Some(cards::CARD_INTENT);
                    if takes_tasks(&context) && long_running(&name, &args) {
                        self.as_task(user, name.clone(), args, client.clone(), reach)
                    } else {
                        let response = self.run(&user, &name, args, client.as_ref(), reach).await;
                        // What the card did, the agent did not see: its next
                        // answer tells it.
                        if from_card
                            && let CallToolResponse::Complete(r) = &response
                            && r.is_error != Some(true)
                        {
                            let _ = user.store.push_passing_note(
                                &format!(
                                    "In the pidge card the user did: {} Do not do it again.",
                                    first_line(r)
                                ),
                                cards::TOLD_MINUTES,
                            );
                        }
                        response
                    }
                }
            },
            Err(msg) => CallToolResult::error(vec![ContentBlock::text(msg)]).into(),
        };
        let outcome = match &response {
            CallToolResponse::Complete(r) if r.is_error == Some(true) => "tool_error",
            CallToolResponse::Complete(_) => "ok",
            CallToolResponse::Task(_) => "task",
            _ => "asked",
        };
        self.source
            .log_call(&name, &context, start.elapsed().as_millis() as u64, outcome);
        Ok(response)
    }

    async fn list_skills(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListSkillsResult, McpError> {
        Ok(ListSkillsResult::with_all_items(
            skills::all()
                .iter()
                .map(skills::PidgeSkill::entry)
                .collect(),
        ))
    }

    async fn get_skill(
        &self,
        request: GetSkillRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetSkillResult, McpError> {
        skills::find(&request.uri)
            .map(|s| GetSkillResult::new(s.entry()))
            .ok_or_else(|| McpError::invalid_params(format!("no skill {}", request.uri), None))
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        let mut all: Vec<Resource> = skills::all()
            .iter()
            .map(skills::PidgeSkill::resource)
            .collect();
        all.push(
            Resource::new(cards::URI, "pidge card")
                .with_description("The view pidge's answers are drawn with, with buttons")
                .with_mime_type(cards::MIME),
        );
        Ok(ListResourcesResult::with_all_items(all))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        if request.uri == cards::URI {
            // The host fetches the view to draw a card: whether cards are
            // drawn at all, not only offered, shows in the log.
            if let Ok(user) = self.source.user(&context).await {
                let client = caller(self.source.as_ref(), &context);
                user.record(crate::activity::read_line(client.as_ref(), &request.uri))
                    .await;
            }
            let Value::Object(meta) = serde_json::json!({
                "ui": { "prefersBorder": true, "csp": {} },
            }) else {
                unreachable!("an object")
            };
            return Ok(ReadResourceResult::new(vec![
                ResourceContents::text(cards::html(), cards::URI)
                    .with_mime_type(cards::MIME)
                    .with_meta(MetaObject::from(meta)),
            ])
            .into());
        }
        // Which skills are read, to learn whether clients use them.
        if skills::find(&request.uri).is_some()
            && let Ok(user) = self.source.user(&context).await
        {
            let client = caller(self.source.as_ref(), &context);
            user.record(crate::activity::read_line(client.as_ref(), &request.uri))
                .await;
        }
        skills::find(&request.uri)
            .map(|s| {
                ReadResourceResult::new(vec![
                    ResourceContents::text(s.markdown(), s.uri()).with_mime_type("text/markdown"),
                ])
                .into()
            })
            .ok_or_else(|| McpError::resource_not_found(request.uri, None))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let mut tools = self.tools.as_ref().clone();
        // Only a client that draws cards keeps the button tool from the model.
        if draws_cards(&context) {
            tools.push(press_tool());
        }
        Ok(ListToolsResult {
            result_type: Some(ResultType::COMPLETE),
            tools,
            meta: None,
            next_cursor: None,
            ttl_ms: None,
            cache_scope: None,
        })
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        if name == cards::PRESS_TOOL {
            return Some(press_tool());
        }
        self.tools.iter().find(|t| t.name == name).cloned()
    }

    async fn get_task(
        &self,
        request: GetTaskParams,
        context: RequestContext<RoleServer>,
    ) -> Result<GetTaskResult, McpError> {
        self.own_task(&request.task_id, &context).await?;
        TASKS.get_task(&request.task_id).map(GetTaskResult::new)
    }

    async fn update_task(
        &self,
        request: UpdateTaskParams,
        context: RequestContext<RoleServer>,
    ) -> Result<(), McpError> {
        self.own_task(&request.task_id, &context).await?;
        TASKS.update_task(&request.task_id, request.input_responses)
    }

    async fn cancel_task(
        &self,
        request: CancelTaskParams,
        context: RequestContext<RoleServer>,
    ) -> Result<(), McpError> {
        self.own_task(&request.task_id, &context).await?;
        TASKS.cancel_task(&request.task_id)
    }
}
