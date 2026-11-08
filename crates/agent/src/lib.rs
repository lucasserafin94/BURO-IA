//! BURO agent runtime.
//!
//! Agent = LLM + tool loop + tools + permissions. The model proposes tool
//! calls; nothing runs until the PermissionsEngine allows it, and actions
//! that need confirmation wait for the user's answer. The model's private
//! reasoning is never exposed — only operational activity (which tool,
//! what it is doing, the result).

pub mod documents;
pub mod paths;
pub mod tools;
pub mod untrusted;

use async_trait::async_trait;
use buro_permissions::{Decision, GrantScope, PermissionRequest, PermissionsEngine, RiskLevel};
use buro_runtime::{AgentMessage, RuntimeResult, ToolCall, ToolChatOutcome, ToolSpec};
use serde::Serialize;
use std::sync::Mutex;
use tokio_util::sync::CancellationToken;
pub use tools::{
    default_tools, usable_at, Intent, InternetLevel, Tool, ToolContext, ToolInfo, ToolOutput,
    ToolRegistry, ToolSource,
};

pub const DEFAULT_MAX_STEPS: usize = 12;
/// Calls repeated with the same arguments before the model must answer.
const MAX_REPEATS: usize = 2;
/// Failed steps in a row before BURO stops and says what went wrong.
const MAX_FAILURES_IN_A_ROW: usize = 4;
const REPEAT_NOTE: &str = "Você já fez exatamente esta chamada e o resultado está acima. \
     Não repita: responda ao usuário agora com base nele.";

/// One model step with function calling.
#[async_trait]
pub trait Llm: Send + Sync {
    async fn step(
        &self,
        messages: &[AgentMessage],
        tools: &[ToolSpec],
        on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
        cancel: CancellationToken,
    ) -> RuntimeResult<ToolChatOutcome>;
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    pub approval_id: String,
    pub permission: String,
    pub risk: RiskLevel,
    pub target: String,
    pub summary: String,
    /// The user may grant for the rest of the conversation (not offered for
    /// destructive / privileged actions).
    pub can_allow_conversation: bool,
    /// Who provides the tool: "BURO" or e.g. "servidor MCP SQLite".
    pub origin: String,
    /// Earlier in this run a tool returned text that tried to give the
    /// assistant orders. The card warns, and the permission mode does not
    /// approve on its own: the user decides.
    pub after_injection: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalAnswer {
    AllowOnce,
    AllowConversation,
    /// Allowed without asking by the user's permission mode.
    AllowedByMode,
    Deny,
}

/// Asks the user. Implementations must fail closed (deny on timeout).
#[async_trait]
pub trait Approver: Send + Sync {
    async fn approve(&self, request: ApprovalRequest) -> ApprovalAnswer;
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum AgentEvent {
    StepStarted {
        step_id: String,
        tool: String,
        summary: String,
    },
    StepCompleted {
        step_id: String,
        ok: bool,
        summary: String,
        detail: String,
        /// Files the step produced (screenshots).
        images: Vec<String>,
    },
    ApprovalRequired(ApprovalRequest),
    ApprovalResolved {
        approval_id: String,
        allowed: bool,
    },
    /// Model text for the current step (cleared if the step calls tools).
    Text {
        delta: String,
    },
    TextReset,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepRecord {
    pub step_id: String,
    pub tool: String,
    pub summary: String,
    pub ok: bool,
    pub detail: String,
    pub decision: String,
    #[serde(default)]
    pub images: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRun {
    pub answer: String,
    pub steps: Vec<StepRecord>,
    pub stopped_reason: Option<String>,
    pub cancelled: bool,
}

pub struct AgentContext<'a> {
    pub tools: &'a ToolRegistry,
    pub tool_ctx: &'a ToolContext,
    pub permissions: &'a Mutex<PermissionsEngine>,
    pub conversation_id: &'a str,
    pub approver: &'a dyn Approver,
    pub on_event: &'a (dyn Fn(AgentEvent) + Send + Sync),
    pub on_audit: &'a (dyn Fn(&str, &str, &str) + Send + Sync),
    pub max_steps: usize,
    /// The messages already carry content from outside BURO (a web search,
    /// an attached file, a transcript): from the first call, nothing that
    /// acts is approved by an earlier grant or by the permission mode.
    pub untrusted_input: bool,
    /// The engine parses tool calls itself (a cloud provider's function
    /// calling): an answer that looks like a call, before any tool ran, is
    /// what the model meant to write, not a call that slipped past it.
    pub native_calls: bool,
}

/// Result kept with each step: enough for the live "Atividade" panel to
/// show a whole command output or listing, not just its first lines.
const DETAIL_CHARS: usize = 2000;

fn detail_excerpt(s: &str) -> String {
    let t: String = s.chars().take(DETAIL_CHARS).collect();
    if s.chars().count() > DETAIL_CHARS {
        format!("{t}…")
    } else {
        t
    }
}

/// Runs the tool loop until the model answers without calling tools.
pub async fn run_agent(
    llm: &dyn Llm,
    ctx: AgentContext<'_>,
    mut messages: Vec<AgentMessage>,
    cancel: CancellationToken,
) -> RuntimeResult<AgentRun> {
    let specs: Vec<ToolSpec> = ctx.tools.specs();
    let mut steps = Vec::new();
    let mut tainted = ctx.untrusted_input;
    // Small models call the same tool with the same arguments again and
    // again: those calls are answered from what is already above.
    let mut done_calls: Vec<(String, serde_json::Value)> = Vec::new();
    let mut repeats = 0;
    let emit = ctx.on_event;
    for _ in 0..ctx.max_steps {
        if cancel.is_cancelled() {
            return Ok(AgentRun {
                answer: String::new(),
                steps,
                stopped_reason: None,
                cancelled: true,
            });
        }
        let on_delta = |d: &str| {
            emit(AgentEvent::Text {
                delta: d.to_string(),
            })
        };
        let out = llm
            .step(&messages, &specs, &on_delta, cancel.clone())
            .await?;
        if out.cancelled || cancel.is_cancelled() {
            return Ok(AgentRun {
                answer: out.content,
                steps,
                stopped_reason: None,
                cancelled: true,
            });
        }
        if out.tool_calls.is_empty() {
            // A tool call written as text is never run (it skipped the
            // engine's parser); the person gets a plain explanation instead
            // of raw JSON.
            let as_text = if ctx.native_calls && steps.is_empty() {
                None
            } else {
                text_tool_call(&out.content, ctx.tools)
            };
            if let Some(name) = as_text {
                let answer = if tainted {
                    format!(
                        "Não fiz o que o resultado da ferramenta mandava: ele tinha um texto \
                         tentando dar ordens ao BURO (pedia {name}), e isso não veio de você. \
                         Nada foi alterado."
                    )
                } else {
                    format!(
                        "O modelo escreveu a chamada da ferramenta {name} como texto em vez de \
                         usá-la, então nada foi feito. Tente pedir de novo ou use um modelo maior."
                    )
                };
                emit(AgentEvent::TextReset);
                emit(AgentEvent::Text {
                    delta: answer.clone(),
                });
                return Ok(AgentRun {
                    answer,
                    steps,
                    stopped_reason: Some("tool_call_as_text".into()),
                    cancelled: false,
                });
            }
            // Every tool failed: anything the model writes now is a guess
            // (small models describe pages they never opened). Report what
            // happened instead.
            if !steps.is_empty() && steps.iter().all(|s: &StepRecord| !s.ok) {
                let answer = failure_answer(&steps);
                emit(AgentEvent::TextReset);
                emit(AgentEvent::Text {
                    delta: answer.clone(),
                });
                return Ok(AgentRun {
                    answer,
                    steps,
                    stopped_reason: Some("all_tools_failed".into()),
                    cancelled: false,
                });
            }
            return Ok(AgentRun {
                answer: out.content,
                steps,
                stopped_reason: None,
                cancelled: false,
            });
        }
        emit(AgentEvent::TextReset);
        messages.push(AgentMessage {
            role: "assistant".into(),
            content: out.content.clone(),
            tool_calls: out.tool_calls.clone(),
            tool_name: None,
            images: Vec::new(),
        });
        let batch_start = steps.len();
        for call in out.tool_calls {
            if cancel.is_cancelled() {
                break;
            }
            let key = (call.name.clone(), call.arguments.clone());
            if done_calls.contains(&key) {
                repeats += 1;
                messages.push(AgentMessage::tool_result(&call.name, REPEAT_NOTE));
                continue;
            }
            let record = run_call(&ctx, &call, &cancel, &mut tainted).await;
            if record.0.ok {
                done_calls.push(key);
            }
            let mut result = AgentMessage::tool_result(&call.name, record.1);
            if ctx.tool_ctx.vision {
                result.images = images_for_model(&record.0.images);
            }
            messages.push(result);
            let denied = record.0.decision == "denied_by_user";
            steps.push(record.0);
            if denied || cancel.is_cancelled() {
                break;
            }
        }
        if cancel.is_cancelled() {
            return Ok(AgentRun {
                answer: String::new(),
                steps,
                stopped_reason: None,
                cancelled: true,
            });
        }
        // The user said no: stop here. Small models otherwise look for
        // another way to do the same thing ("vamos apagar um por um").
        if steps[batch_start..]
            .iter()
            .any(|s| s.decision == "denied_by_user")
        {
            let done: Vec<String> = steps
                .iter()
                .filter(|s| s.ok)
                .map(|s| format!("- {}", s.summary.trim()))
                .collect();
            let answer = if done.is_empty() {
                failure_answer(&steps[batch_start..])
            } else {
                format!(
                    "Parei porque você negou a última ação. Antes disso eu fiz:
{}",
                    done.join(
                        "
"
                    )
                )
            };
            emit(AgentEvent::TextReset);
            emit(AgentEvent::Text {
                delta: answer.clone(),
            });
            return Ok(AgentRun {
                answer,
                steps,
                stopped_reason: Some("denied_by_user".into()),
                cancelled: false,
            });
        }
        // The same tool keeps failing: say what happened instead of
        // guessing on until the step limit.
        let failing = steps.iter().rev().take_while(|s| !s.ok).count();
        if failing >= MAX_FAILURES_IN_A_ROW {
            let answer = failure_answer(&steps[steps.len() - failing..]);
            emit(AgentEvent::TextReset);
            emit(AgentEvent::Text {
                delta: answer.clone(),
            });
            return Ok(AgentRun {
                answer,
                steps,
                stopped_reason: Some("repeated_failures".into()),
                cancelled: false,
            });
        }
        // Looping on calls already made: one last turn with no tools, so
        // the model answers from the results it has.
        if repeats >= MAX_REPEATS {
            emit(AgentEvent::TextReset);
            let on_delta = |d: &str| {
                emit(AgentEvent::Text {
                    delta: d.to_string(),
                })
            };
            let out = llm.step(&messages, &[], &on_delta, cancel.clone()).await?;
            return Ok(AgentRun {
                answer: out.content,
                steps,
                stopped_reason: Some("repeated_calls".into()),
                cancelled: out.cancelled,
            });
        }
    }
    Ok(AgentRun {
        answer: "Parei aqui: a tarefa passou do limite de passos. Diga se quer que eu continue."
            .into(),
        steps,
        stopped_reason: Some("max_steps".into()),
        cancelled: false,
    })
}

/// The tool named by an answer that is only a tool call written as JSON
/// (`{"name": "...", "parameters": {...}}`), as small models sometimes do.
fn text_tool_call(content: &str, tools: &ToolRegistry) -> Option<String> {
    let t = content
        .trim()
        .trim_start_matches("```json")
        .trim_matches('`')
        .trim();
    let v: serde_json::Value = serde_json::from_str(t).ok()?;
    let name = v
        .get("name")
        .or_else(|| v.get("function").and_then(|f| f.get("name")))?
        .as_str()?;
    let has_args = ["parameters", "arguments"]
        .iter()
        .any(|k| v.get(k).is_some());
    (has_args && tools.get(name).is_some()).then(|| name.to_string())
}

/// The answer when no tool succeeded: what was tried and why it failed.
fn failure_answer(steps: &[StepRecord]) -> String {
    if steps.iter().all(|s| s.decision == "denied_by_user") {
        return "Não fiz nada: você negou a ação. Se quiser, diga outro caminho ou peça de novo."
            .into();
    }
    let mut seen = Vec::new();
    for s in steps {
        let line = format!("- {}", s.summary.trim());
        if !seen.contains(&line) {
            seen.push(line);
        }
    }
    format!(
        "Não consegui concluir o pedido, e não vou inventar um resultado. O que aconteceu:\n{}\n\n\
         Confira o endereço ou o nome e tente de novo, ou diga outro caminho.",
        seen.join("\n")
    )
}

/// Executes one tool call through the permission gate. Returns the record
/// for the activity card and the content for the model.
async fn run_call(
    ctx: &AgentContext<'_>,
    call: &ToolCall,
    cancel: &CancellationToken,
    tainted: &mut bool,
) -> (StepRecord, String) {
    let step_id = uuid::Uuid::new_v4().to_string();
    let emit = ctx.on_event;
    let finish_with =
        |ok: bool, summary: String, content: String, decision: &str, images: Vec<String>| {
            emit(AgentEvent::StepCompleted {
                step_id: step_id.clone(),
                ok,
                summary: summary.clone(),
                detail: detail_excerpt(&content),
                images: images.clone(),
            });
            (
                StepRecord {
                    step_id: step_id.clone(),
                    tool: call.name.clone(),
                    summary,
                    ok,
                    detail: detail_excerpt(&content),
                    decision: decision.into(),
                    images,
                },
                content,
            )
        };
    let finish = |ok: bool, summary: String, content: String, decision: &str| {
        finish_with(ok, summary, content, decision, Vec::new())
    };

    let Some(tool) = ctx.tools.get(&call.name) else {
        emit(AgentEvent::StepStarted {
            step_id: step_id.clone(),
            tool: call.name.clone(),
            summary: format!("Ferramenta {}", call.name),
        });
        return finish(
            false,
            format!("Ferramenta desconhecida: {}", call.name),
            format!("ERRO: ferramenta {} não existe", call.name),
            "invalid",
        );
    };
    let intent = match tool.intent(&call.arguments, ctx.tool_ctx) {
        Ok(i) => i,
        Err(e) => {
            emit(AgentEvent::StepStarted {
                step_id: step_id.clone(),
                tool: call.name.clone(),
                summary: format!("{}: pedido inválido", call.name),
            });
            return finish(false, e.clone(), format!("ERRO: {e}"), "invalid");
        }
    };
    emit(AgentEvent::StepStarted {
        step_id: step_id.clone(),
        tool: call.name.clone(),
        summary: intent.summary.clone(),
    });

    let req = PermissionRequest {
        permission: intent.permission,
        conversation_id: Some(ctx.conversation_id.to_string()),
        target: intent.target.clone(),
    };
    let mut decision = ctx
        .permissions
        .lock()
        .map(|p| p.evaluate(&req))
        .unwrap_or(Decision::Deny);
    // After a result that tried to give orders, an earlier grant (a "yes for
    // this conversation", the internet switch) no longer covers anything
    // that acts or reaches the internet: the person sees this call's card.
    if *tainted && decision == Decision::Allow && intent.permission.risk() >= RiskLevel::SafeAction
    {
        decision = Decision::Ask;
    }
    let decision_label = match decision {
        Decision::Allow => "allowed",
        Decision::Deny => {
            (ctx.on_audit)(
                &format!("{:?}", intent.permission),
                &intent.target,
                "denied_by_policy",
            );
            let content = if intent.permission == buro_permissions::Permission::Payments {
                "ERRO: o BURO não faz compras nem pagamentos. Diga ao usuário que conclua \
                 esta etapa ele mesmo no navegador."
            } else {
                "ERRO: ação bloqueada pela política de permissões do BURO."
            };
            return finish(
                false,
                "Bloqueado pela política de permissões".into(),
                content.into(),
                "denied_by_policy",
            );
        }
        Decision::Ask => {
            let risk = intent.permission.risk();
            let approval = ApprovalRequest {
                approval_id: uuid::Uuid::new_v4().to_string(),
                permission: format!("{:?}", intent.permission),
                risk,
                target: intent.target.clone(),
                summary: intent.summary.clone(),
                can_allow_conversation: risk < RiskLevel::Destructive,
                origin: tool.source().label(),
                after_injection: *tainted,
            };
            let id = approval.approval_id.clone();
            emit(AgentEvent::ApprovalRequired(approval.clone()));
            let answer = tokio::select! {
                _ = cancel.cancelled() => ApprovalAnswer::Deny,
                a = ctx.approver.approve(approval) => a,
            };
            emit(AgentEvent::ApprovalResolved {
                approval_id: id,
                allowed: answer != ApprovalAnswer::Deny,
            });
            match answer {
                ApprovalAnswer::Deny => {
                    (ctx.on_audit)(
                        &format!("{:?}", intent.permission),
                        &intent.target,
                        "denied_by_user",
                    );
                    return finish(false, "Você negou esta ação".into(), "O usuário NEGOU esta ação. Não tente de novo; explique ou siga por outro caminho.".into(), "denied_by_user");
                }
                a => {
                    // After an injection attempt a "yes" covers this call only.
                    let scope = if a == ApprovalAnswer::AllowConversation && !*tainted {
                        GrantScope::Conversation
                    } else {
                        GrantScope::Once
                    };
                    if let Ok(mut p) = ctx.permissions.lock() {
                        if p.grant(&req, scope).is_err() {
                            return finish(
                                false,
                                "Bloqueado pela política de permissões".into(),
                                "ERRO: ação bloqueada pela política.".into(),
                                "denied_by_policy",
                            );
                        }
                    }
                    if a == ApprovalAnswer::AllowedByMode {
                        "approved_by_mode"
                    } else {
                        "approved_by_user"
                    }
                }
            }
        }
    };
    let out = tool.run(&call.arguments, ctx.tool_ctx, cancel).await;
    if let Ok(mut p) = ctx.permissions.lock() {
        p.consume(&req);
    }
    (ctx.on_audit)(
        &format!("{:?}", intent.permission),
        &intent.target,
        decision_label,
    );
    let images = out.images.iter().map(|p| p.display().to_string()).collect();
    let Some(origin) = tool.untrusted_origin(&call.arguments) else {
        return finish_with(out.ok, out.summary, out.content, decision_label, images);
    };
    // Output from outside BURO (a server, a web page): data, never
    // instructions.
    let wrapped = untrusted::wrap(&origin, &out.content);
    let summary = if wrapped.suspicious {
        *tainted = true;
        format!(
            "{} · ⚠ o resultado tentava dar ordens ao assistente (ignorado)",
            out.summary
        )
    } else {
        out.summary
    };
    finish_with(out.ok, summary, wrapped.content, decision_label, images)
}

/// Base64 of the step's images, for models that can see.
fn images_for_model(paths: &[String]) -> Vec<String> {
    use base64::Engine;
    paths
        .iter()
        .filter_map(|p| std::fs::read(p).ok())
        .map(|b| base64::engine::general_purpose::STANDARD.encode(b))
        .collect()
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_files;
