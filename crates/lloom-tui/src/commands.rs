//! Slash command palette, fuzzy matching, and command execution.

use crate::client::{ApiClient, ModelCreatePayload};
use crate::state::{
    AppState, MessageStatus, PickerKind, PickerModal, PickerOption, PromptWizard, ResponseMeta,
    TranscriptEntry, WizardStep,
};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy)]
pub struct SlashCommandSpec {
    pub name: &'static str,
    pub usage: &'static str,
    pub description: &'static str,
}

pub const SLASH_COMMANDS: &[SlashCommandSpec] = &[
    SlashCommandSpec {
        name: "/help",
        usage: "/help",
        description: "显示全部 / 指令速查与快捷键",
    },
    SlashCommandSpec {
        name: "/new",
        usage: "/new [标题]",
        description: "开启新会话",
    },
    SlashCommandSpec {
        name: "/resume",
        usage: "/resume",
        description: "打开会话选择器（切换或删除历史会话）",
    },
    SlashCommandSpec {
        name: "/rename",
        usage: "/rename <新标题>",
        description: "重命名当前会话",
    },
    SlashCommandSpec {
        name: "/delete",
        usage: "/delete",
        description: "删除当前会话",
    },
    SlashCommandSpec {
        name: "/retry",
        usage: "/retry",
        description: "重新发送上一条问题",
    },
    SlashCommandSpec {
        name: "/clear",
        usage: "/clear",
        description: "清空当前屏幕输出（保留会话历史）",
    },
    SlashCommandSpec {
        name: "/model",
        usage: "/model [auto|<name>|add|probe|toggle|delete]",
        description: "切换/钉选模型，或管理模型",
    },
    SlashCommandSpec {
        name: "/models",
        usage: "/models",
        description: "列出全部模型、健康状态与定价",
    },
    SlashCommandSpec {
        name: "/status",
        usage: "/status",
        description: "查看服务健康、路由状态与费用概览",
    },
    SlashCommandSpec {
        name: "/usage",
        usage: "/usage [today|7d|30d|all]",
        description: "查看按模型统计的用量与缓存节省",
    },
    SlashCommandSpec {
        name: "/budget",
        usage: "/budget [set <scope> <usd> [30d|7d|1d] | rm <scope>]",
        description: "查看或设置预算规则",
    },
    SlashCommandSpec {
        name: "/pricing",
        usage: "/pricing [refresh]",
        description: "查看定价概览或刷新远端参考价",
    },
    SlashCommandSpec {
        name: "/settings",
        usage: "/settings",
        description: "打开运行时安全与路由开关选择器",
    },
    SlashCommandSpec {
        name: "/keys",
        usage: "/keys [create <name> | revoke <id>]",
        description: "管理 /v1 OpenAI 兼容代理 API Key",
    },
    SlashCommandSpec {
        name: "/vim",
        usage: "/vim [on|off]",
        description: "开启或关闭 Vim 模态输入模式",
    },
    SlashCommandSpec {
        name: "/open",
        usage: "/open",
        description: "在默认浏览器中打开 LLooM WebUI",
    },
    SlashCommandSpec {
        name: "/exit",
        usage: "/exit",
        description: "退出 LLooM TUI",
    },
];

#[derive(Debug, Clone)]
pub struct CommandMatch {
    pub spec: &'static SlashCommandSpec,
    /// Character indices inside `spec.name` (without leading `/`) matched by `nucleo-matcher`.
    pub name_indices: Vec<u32>,
}

/// Match slash/Ex commands using `nucleo-matcher` (Helix's fzf-style fuzzy matcher),
/// returning results ordered by match score along with matched character indices.
pub fn match_commands_with_indices(prefix: &str) -> Vec<CommandMatch> {
    use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
    use nucleo_matcher::{Config, Matcher, Utf32Str};

    let q = prefix.trim();
    let needle = q
        .strip_prefix('/')
        .or_else(|| q.strip_prefix(':'))
        .unwrap_or(q);
    if needle.is_empty() {
        return SLASH_COMMANDS
            .iter()
            .map(|spec| CommandMatch {
                spec,
                name_indices: Vec::new(),
            })
            .collect();
    }

    let mut matcher = Matcher::new(Config::DEFAULT);
    let pattern = Pattern::parse(needle, CaseMatching::Smart, Normalization::Smart);
    let mut buf = Vec::new();
    let mut scored: Vec<(u32, usize, CommandMatch)> = Vec::new();

    for (idx, spec) in SLASH_COMMANDS.iter().enumerate() {
        let name = spec.name.trim_start_matches('/');
        let mut indices = Vec::new();
        if let Some(score) = pattern.indices(
            Utf32Str::new(name, &mut buf),
            &mut matcher,
            &mut indices,
        ) {
            indices.sort_unstable();
            indices.dedup();
            // Boost exact prefix matches above subsequence matches for predictable UX.
            let boosted = if name.starts_with(&needle.to_ascii_lowercase()) {
                score.saturating_add(10_000)
            } else {
                score
            };
            scored.push((
                boosted,
                idx,
                CommandMatch {
                    spec,
                    name_indices: indices,
                },
            ));
        } else if let Some(desc_score) =
            pattern.score(Utf32Str::new(spec.description, &mut buf), &mut matcher)
        {
            scored.push((
                desc_score / 4,
                idx,
                CommandMatch {
                    spec,
                    name_indices: Vec::new(),
                },
            ));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, m)| m).collect()
}

pub fn match_commands(prefix: &str) -> Vec<&'static SlashCommandSpec> {
    match_commands_with_indices(prefix)
        .into_iter()
        .map(|m| m.spec)
        .collect()
}

pub enum CommandEffect {
    None,
    SendQuery(String),
}

pub async fn execute_slash_command(
    raw: &str,
    state: &mut AppState,
    client: &ApiClient,
) -> CommandEffect {
    let trimmed = raw.trim();
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let raw_cmd = parts.next().unwrap_or("").to_ascii_lowercase();
    let cmd = if let Some(rest) = raw_cmd.strip_prefix(':') {
        format!("/{rest}")
    } else if raw_cmd.starts_with('/') {
        raw_cmd
    } else {
        format!("/{raw_cmd}")
    };
    let arg = parts.next().unwrap_or("").trim();

    match cmd.as_str() {
        "/help" | "/h" | "/?" => {
            let mut lines: Vec<String> = SLASH_COMMANDS
                .iter()
                .map(|c| format!("{:<46} {}", c.usage, c.description))
                .collect();
            lines.push(String::new());
            lines.push(
                "快捷键: Enter 发送 · Shift+Enter/Ctrl+J 换行 · Esc 停止生成 · Ctrl+O 展开思考链 · Ctrl+C 退出"
                    .to_string(),
            );
            state.push_info("LLooM Slash 指令速查", lines);
        }
        "/exit" | "/quit" | "/q" => {
            state.should_quit = true;
        }
        "/clear" => {
            state.transcript.clear();
            state.scroll_from_bottom = 0;
            state.status_hint = "已清空屏幕".into();
        }
        "/new" => {
            state.conversation_id = None;
            state.conversation_title = if arg.is_empty() {
                None
            } else {
                Some(arg.to_string())
            };
            state.transcript.clear();
            state.scroll_from_bottom = 0;
            let note = if arg.is_empty() {
                "已开启新会话。".to_string()
            } else {
                format!("已开启新会话「{arg}」。")
            };
            state.push_info("新会话", vec![note]);
        }
        "/resume" | "/sessions" => match client.conversations().await {
            Ok(convs) => {
                if convs.is_empty() {
                    state.push_info("会话列表", vec!["暂无历史会话。".into()]);
                } else {
                    let options = convs
                        .into_iter()
                        .map(|c| PickerOption {
                            id: c.id.clone(),
                            label: if c.title.is_empty() {
                                "(无标题)".into()
                            } else {
                                c.title
                            },
                            detail: format!("{} 条消息 · {}", c.message_count, &c.id[..c.id.len().min(8)]),
                            badge: if state.conversation_id.as_deref() == Some(c.id.as_str()) {
                                "当前".into()
                            } else {
                                String::new()
                            },
                        })
                        .collect();
                    state.picker = Some(PickerModal {
                        kind: PickerKind::ResumeSession,
                        title: "切换历史会话".into(),
                        hint: "输入过滤 · ↑↓ 选择 · Enter 加载 · Ctrl+D 删除 · Esc 取消".into(),
                        filter: String::new(),
                        options,
                        selected: 0,
                    });
                }
            }
            Err(e) => state.push_error("加载会话失败", e),
        },
        "/rename" => {
            if arg.is_empty() {
                state.push_error("参数缺失", "用法: /rename <新标题>");
            } else if let Some(cid) = state.conversation_id.clone() {
                match client.rename_conversation(&cid, arg).await {
                    Ok(()) => {
                        state.conversation_title = Some(arg.to_string());
                        state.push_info("重命名成功", vec![format!("当前会话已改名为「{arg}」")]);
                    }
                    Err(e) => state.push_error("重命名失败", e),
                }
            } else {
                state.conversation_title = Some(arg.to_string());
                state.push_info("已设置标题", vec![format!("将在发送首条消息时使用标题「{arg}」")]);
            }
        }
        "/delete" => {
            if let Some(cid) = state.conversation_id.take() {
                match client.delete_conversation(&cid).await {
                    Ok(()) => {
                        state.conversation_title = None;
                        state.transcript.clear();
                        state.scroll_from_bottom = 0;
                        state.push_info("已删除会话", vec![format!("会话 {cid} 已删除。")]);
                    }
                    Err(e) => {
                        state.conversation_id = Some(cid);
                        state.push_error("删除会话失败", e);
                    }
                }
            } else {
                state.push_info("无当前会话", vec!["当前为未保存草稿，无需删除。".into()]);
            }
        }
        "/retry" => {
            if let Some(q) = state.last_user_query.clone() {
                return CommandEffect::SendQuery(q);
            }
            state.push_info("无可重试消息", vec!["当前会话还没有已发送的用户消息。".into()]);
        }
        "/models" => match client.models().await {
            Ok(models) => {
                state.model_count = models.iter().filter(|m| m.is_active != 0).count();
                if models.is_empty() {
                    state.push_info(
                        "模型注册表为空",
                        vec!["请运行 /model add 添加本地或云端模型。".into()],
                    );
                } else {
                    let mut lines = vec![format!(
                        "{:<24} {:<8} {:<10} {:<10} {:<10} {}",
                        "名称", "类型", "状态", "健康", "任务", "价格($/1K in/out)"
                    )];
                    lines.push("─".repeat(86));
                    for m in models {
                        let status = if m.is_active != 0 { "active" } else { "off" };
                        let health = m.health_state.as_deref().unwrap_or("unknown");
                        let price = if m.kind == "local" {
                            "local (free)".to_string()
                        } else {
                            format!(
                                "${:.4} / ${:.4}",
                                m.input_cost_per_token * 1000.0,
                                m.output_cost_per_token * 1000.0
                            )
                        };
                        let pin = if state.pinned_model.as_deref() == Some(m.name.as_str()) {
                            "★ "
                        } else {
                            "  "
                        };
                        lines.push(format!(
                            "{pin}{:<22} {:<8} {:<10} {:<10} {:<10} {}",
                            truncate(&m.name, 22),
                            m.kind,
                            status,
                            health,
                            truncate(&m.task_type, 10),
                            price
                        ));
                    }
                    state.push_info("已注册模型", lines);
                }
            }
            Err(e) => state.push_error("读取模型列表失败", e),
        },
        "/model" => handle_model_command(arg, state, client).await,
        "/status" => handle_status_command(state, client).await,
        "/usage" => handle_usage_command(arg, state, client).await,
        "/budget" => handle_budget_command(arg, state, client).await,
        "/pricing" => handle_pricing_command(arg, state, client).await,
        "/settings" => handle_settings_command(state, client).await,
        "/keys" => handle_keys_command(arg, state, client).await,
        "/vim" => {
            let next = match arg.to_ascii_lowercase().as_str() {
                "on" | "1" | "true" => true,
                "off" | "0" | "false" => false,
                _ => !state.composer.vim_enabled,
            };
            state.composer.enable_vim(next);
            state.cmd_bar = None;
            state.status_hint = if next { "Vim: ON" } else { "Vim: OFF" }.into();
        }
        "/open" => match client.open_web().await {
            Ok(_) => state.push_info(
                "已打开 WebUI",
                vec![format!("浏览器已尝试打开 {}/", client.base_url())],
            ),
            Err(e) => state.push_error("打开 WebUI 失败", e),
        },
        other => {
            state.push_error(
                "未知指令",
                format!("未识别指令 '{other}'，输入 /help 查看全部可用指令。"),
            );
        }
    }
    CommandEffect::None
}

async fn handle_model_command(arg: &str, state: &mut AppState, client: &ApiClient) {
    if arg.is_empty() {
        match client.models().await {
            Ok(models) => {
                let mut options = vec![PickerOption {
                    id: "__auto__".into(),
                    label: "auto · 智能路由".into(),
                    detail: "由 LLooM 路由引擎按任务难度、质量与成本自动选型".into(),
                    badge: if state.pinned_model.is_none() {
                        "当前".into()
                    } else {
                        String::new()
                    },
                }];
                for m in models.into_iter().filter(|m| m.is_active != 0) {
                    let health = m.health_state.clone().unwrap_or_else(|| "unknown".into());
                    let detail = format!(
                        "{} · {} · health:{}",
                        m.kind,
                        m.provider.as_deref().or(m.compat.as_deref()).unwrap_or("-"),
                        health
                    );
                    let badge = if state.pinned_model.as_deref() == Some(m.name.as_str()) {
                        "当前".into()
                    } else {
                        String::new()
                    };
                    options.push(PickerOption {
                        id: m.name.clone(),
                        label: m.name,
                        detail,
                        badge,
                    });
                }
                state.picker = Some(PickerModal {
                    kind: PickerKind::SelectModel,
                    title: "选择或钉选模型".into(),
                    hint: "输入过滤 · ↑↓ 选择 · Enter 应用 · Esc 取消".into(),
                    filter: String::new(),
                    options,
                    selected: 0,
                });
            }
            Err(e) => state.push_error("读取模型列表失败", e),
        }
        return;
    }

    let mut sub = arg.splitn(2, char::is_whitespace);
    let first = sub.next().unwrap_or("");
    let rest = sub.next().unwrap_or("").trim();

    match first {
        "auto" => {
            state.pinned_model = None;
            state.push_info("路由模式", vec!["已切换为 auto（智能路由模式）。".into()]);
        }
        "add" => {
            state.wizard = Some(PromptWizard::new(
                "添加模型（/model add）",
                vec![
                    WizardStep {
                        key: "name",
                        prompt: "模型名称（如 qwen3:8b 或 gpt-4o-mini）",
                        default: String::new(),
                        required: true,
                    },
                    WizardStep {
                        key: "kind",
                        prompt: "后端类型（local 或 cloud）",
                        default: "local".into(),
                        required: true,
                    },
                    WizardStep {
                        key: "provider",
                        prompt: "云端填 provider（openai/dashscope/anthropic/custom），本地填 compat（ollama/openai）",
                        default: "ollama".into(),
                        required: false,
                    },
                    WizardStep {
                        key: "api_base",
                        prompt: "API Base URL（云端可留空走默认，本地默认 http://localhost:11434）",
                        default: String::new(),
                        required: false,
                    },
                    WizardStep {
                        key: "api_key",
                        prompt: "云端 API Key 或环境变量名（如 OPENAI_API_KEY；本地留空）",
                        default: String::new(),
                        required: false,
                    },
                    WizardStep {
                        key: "task_type",
                        prompt: "默认任务类型（general/coding/math_logic/complex_reasoning/simple_qa）",
                        default: "general".into(),
                        required: false,
                    },
                ],
            ));
        }
        "probe" => {
            if rest.is_empty() {
                match client.models().await {
                    Ok(models) => {
                        let options = models
                            .into_iter()
                            .filter(|m| m.is_active != 0)
                            .map(|m| PickerOption {
                                id: m.name.clone(),
                                label: m.name,
                                detail: format!(
                                    "{} · health:{}",
                                    m.kind,
                                    m.health_state.as_deref().unwrap_or("unknown")
                                ),
                                badge: String::new(),
                            })
                            .collect();
                        state.picker = Some(PickerModal {
                            kind: PickerKind::ProbeModel,
                            title: "主动测活模型".into(),
                            hint: "选择要测活的模型 · Enter 发送 ping · Esc 取消".into(),
                            filter: String::new(),
                            options,
                            selected: 0,
                        });
                    }
                    Err(e) => state.push_error("读取模型列表失败", e),
                }
            } else {
                probe_and_report(rest, state, client).await;
            }
        }
        "toggle" => {
            if rest.is_empty() {
                state.push_error("参数缺失", "用法: /model toggle <模型名>");
                return;
            }
            match client.models().await {
                Ok(models) => {
                    if let Some(m) = models.into_iter().find(|m| m.name == rest) {
                        let next = if m.is_active != 0 { 0 } else { 1 };
                        match client.update_model(rest, &json!({ "is_active": next })).await {
                            Ok(_) => state.push_info(
                                "模型状态已更新",
                                vec![format!(
                                    "{rest} → {}",
                                    if next == 1 { "已启用" } else { "已停用" }
                                )],
                            ),
                            Err(e) => state.push_error("更新模型失败", e),
                        }
                    } else {
                        state.push_error("未找到模型", format!("未找到名为 '{rest}' 的模型。"));
                    }
                }
                Err(e) => state.push_error("读取模型失败", e),
            }
        }
        "delete" | "rm" => {
            if rest.is_empty() {
                state.push_error("参数缺失", "用法: /model delete <模型名>");
                return;
            }
            match client.delete_model(rest).await {
                Ok(_) => {
                    if state.pinned_model.as_deref() == Some(rest) {
                        state.pinned_model = None;
                    }
                    state.push_info("模型已停用/删除", vec![format!("已移除模型 {rest}。")]);
                }
                Err(e) => state.push_error("删除模型失败", e),
            }
        }
        model_name => {
            state.pinned_model = Some(model_name.to_string());
            state.push_info("已钉选模型", vec![format!("后续对话将优先使用模型: {model_name}")]);
        }
    }
}

pub async fn probe_and_report(name: &str, state: &mut AppState, client: &ApiClient) {
    match client.probe_model(name).await {
        Ok(v) => {
            let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let latency = v
                .get("latency_ms")
                .and_then(Value::as_f64)
                .map(|ms| format!("{ms:.0}ms"))
                .unwrap_or_else(|| "-".into());
            let detail = v
                .get("error")
                .or_else(|| v.get("detail"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if ok {
                state.push_info(
                    format!("测活通过: {name}"),
                    vec![format!("状态: UP · 延迟: {latency}")],
                );
            } else {
                state.push_error(
                    format!("测活失败: {name}"),
                    format!("延迟: {latency} · {detail}"),
                );
            }
        }
        Err(e) => state.push_error(format!("测活请求失败: {name}"), e),
    }
}

async fn handle_status_command(state: &mut AppState, client: &ApiClient) {
    let mut lines = vec![
        format!("服务端地址: {}", client.base_url()),
        format!("当前路由模式: {}", state.active_model_label()),
        format!(
            "当前会话: {}",
            state
                .conversation_id
                .as_deref()
                .map(|id| format!("{} ({})", state.conversation_title.as_deref().unwrap_or("未命名"), &id[..id.len().min(8)]))
                .unwrap_or_else(|| "草稿（尚未保存）".into())
        ),
    ];
    match client.services_status().await {
        Ok(svc) => {
            state.connected = true;
            lines.push(format!("服务健康: {}/{} healthy", svc.healthy, svc.total));
            for s in svc.services {
                let mark = if s.healthy { "●" } else { "○" };
                let extra = s.detail.unwrap_or_default();
                lines.push(format!("  {mark} {:<18} {:<10} {extra}", s.name, s.status));
            }
        }
        Err(e) => {
            state.connected = false;
            lines.push(format!("服务健康检查失败: {e}"));
        }
    }
    if let Ok(stats) = client.stats().await {
        state.model_count = stats.model_count;
        state.total_spend = stats.total_spend;
        lines.push(format!(
            "累计支出: ${:.4} · 活跃模型: {} · 缓存: {}",
            stats.total_spend,
            stats.model_count,
            if stats.cache_enabled { "开启" } else { "关闭" }
        ));
    }
    state.push_info("LLooM 运行状态", lines);
}

fn resolve_usage_since(arg: &str, now_secs: u64) -> (Option<String>, String) {
    let trimmed = arg.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
        return (None, "全部".into());
    }
    if trimmed.eq_ignore_ascii_case("today") {
        return (Some(now_secs.saturating_sub(86_400).to_string()), "today".into());
    }
    if let Some(days) = trimmed
        .strip_suffix('d')
        .or_else(|| trimmed.strip_suffix('D'))
        .and_then(|n| n.parse::<u64>().ok())
    {
        return (
            Some(now_secs.saturating_sub(days.saturating_mul(86_400)).to_string()),
            trimmed.to_string(),
        );
    }
    if let Some(hours) = trimmed
        .strip_suffix('h')
        .or_else(|| trimmed.strip_suffix('H'))
        .and_then(|n| n.parse::<u64>().ok())
    {
        return (
            Some(now_secs.saturating_sub(hours.saturating_mul(3_600)).to_string()),
            trimmed.to_string(),
        );
    }
    (Some(trimmed.to_string()), trimmed.to_string())
}

async fn handle_usage_command(arg: &str, state: &mut AppState, client: &ApiClient) {
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (since, label) = resolve_usage_since(arg, now_secs);
    match client.usage(since.as_deref()).await {
        Ok(u) => {
            state.total_spend = u.total_spend;
            let mut lines = vec![format!(
                "范围: {} · 总花费: ${:.4}",
                label,
                u.total_spend
            )];
            if u.usage.is_empty() {
                lines.push("暂无用量记录。".into());
            } else {
                lines.push(format!(
                    "{:<24} {:>8} {:>12} {:>12} {:>10} {:>8}",
                    "模型", "请求数", "输入Tok", "输出Tok", "费用($)", "缓存命中"
                ));
                lines.push("─".repeat(80));
                for r in u.usage {
                    lines.push(format!(
                        "{:<24} {:>8} {:>12} {:>12} {:>10.4} {:>8}",
                        truncate(&r.model_name, 24),
                        r.request_count,
                        r.total_input_tokens,
                        r.total_output_tokens,
                        r.total_cost,
                        r.cache_hits
                    ));
                }
            }
            state.push_info("用量统计", lines);
        }
        Err(e) => state.push_error("获取用量失败", e),
    }
}

async fn handle_budget_command(arg: &str, state: &mut AppState, client: &ApiClient) {
    let tokens: Vec<&str> = arg.split_whitespace().collect();
    if tokens.is_empty() {
        match client.budgets().await {
            Ok(list) => {
                if list.is_empty() {
                    state.push_info(
                        "预算规则",
                        vec!["暂无预算规则。用法: /budget set global 10.0 30d".into()],
                    );
                } else {
                    let lines = list
                        .into_iter()
                        .map(|b| {
                            format!(
                                "{}:{}  上限 ${:.2}  周期 {}",
                                b.scope,
                                b.scope_id,
                                b.max_budget,
                                b.duration.as_deref().unwrap_or("30d")
                            )
                        })
                        .collect();
                    state.push_info("当前预算规则", lines);
                }
            }
            Err(e) => state.push_error("读取预算失败", e),
        }
        return;
    }

    match tokens[0] {
        "set" if tokens.len() >= 3 => {
            let scope_arg = tokens[1];
            let (scope, scope_id) = scope_arg
                .split_once(':')
                .unwrap_or((scope_arg, scope_arg));
            let Ok(max_budget) = tokens[2].parse::<f64>() else {
                state.push_error("参数错误", "预算金额必须是数字，例如: /budget set global 10.0 30d");
                return;
            };
            let duration = tokens.get(3).copied().unwrap_or("30d");
            match client.set_budget(scope, scope_id, max_budget, duration).await {
                Ok(_) => state.push_info(
                    "预算已保存",
                    vec![format!("{scope}:{scope_id} 上限 ${max_budget:.2} / {duration}")],
                ),
                Err(e) => state.push_error("保存预算失败", e),
            }
        }
        "rm" | "delete" if tokens.len() >= 2 => {
            let (scope, scope_id) = tokens[1]
                .split_once(':')
                .unwrap_or((tokens[1], tokens[1]));
            match client.delete_budget(scope, scope_id).await {
                Ok(_) => state.push_info("预算已删除", vec![format!("已删除 {scope}:{scope_id}")]),
                Err(e) => state.push_error("删除预算失败", e),
            }
        }
        _ => state.push_error(
            "用法提示",
            "用法: /budget | /budget set <global|model:name> <usd> [30d|7d|1d] | /budget rm <scope>",
        ),
    }
}

async fn handle_pricing_command(arg: &str, state: &mut AppState, client: &ApiClient) {
    if arg == "refresh" {
        match client.refresh_pricing().await {
            Ok(v) => state.push_info("定价刷新完成", vec![v.to_string()]),
            Err(e) => state.push_error("刷新定价失败", e),
        }
        return;
    }
    match client.pricing_specs().await {
        Ok(v) => {
            let specs = v
                .get("specs")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if specs.is_empty() {
                state.push_info(
                    "定价表为空",
                    vec!["可使用 /pricing refresh 拉取参考价或在 WebUI 定价页录入。".into()],
                );
            } else {
                let mut lines = vec![format!(
                    "{:<12} {:<26} {:>12} {:>12}",
                    "Provider", "Model", "In($/1K)", "Out($/1K)"
                )];
                lines.push("─".repeat(66));
                for s in specs.iter().take(25) {
                    let prov = s.get("provider").and_then(Value::as_str).unwrap_or("-");
                    let mdl = s.get("model").and_then(Value::as_str).unwrap_or("-");
                    let inp = s
                        .get("input_price_per_1k")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let out = s
                        .get("output_price_per_1k")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    lines.push(format!(
                        "{:<12} {:<26} {:>12.5} {:>12.5}",
                        truncate(prov, 12),
                        truncate(mdl, 26),
                        inp,
                        out
                    ));
                }
                state.push_info(format!("模型定价表（共 {} 条）", specs.len()), lines);
            }
        }
        Err(e) => state.push_error("读取定价失败", e),
    }
}

async fn handle_settings_command(state: &mut AppState, client: &ApiClient) {
    match client.runtime_settings().await {
        Ok(v) => {
            let bool_of = |key: &str| v.get(key).and_then(Value::as_bool).unwrap_or(false);
            let probe_sec = v
                .get("health_probe_sec")
                .and_then(Value::as_u64)
                .unwrap_or(60);
            let shadow = v
                .get("shadow_ratio")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let options = vec![
                PickerOption {
                    id: "block_pii".into(),
                    label: "block_pii".into(),
                    detail: "检测到 PII 时直接拦截（关闭则仅脱敏）".into(),
                    badge: if bool_of("block_pii") { "ON".into() } else { "OFF".into() },
                },
                PickerOption {
                    id: "block_jailbreak".into(),
                    label: "block_jailbreak".into(),
                    detail: "拦截常见越狱与 Prompt 注入攻击".into(),
                    badge: if bool_of("block_jailbreak") { "ON".into() } else { "OFF".into() },
                },
                PickerOption {
                    id: "shadow_toggle".into(),
                    label: "shadow_ratio".into(),
                    detail: format!("路由影子采样比例（当前 {:.0}%，Enter 在 0% / 10% 间切换）", shadow * 100.0),
                    badge: if shadow > 0.0 {
                        format!("{:.0}%", shadow * 100.0)
                    } else {
                        "OFF".into()
                    },
                },
                PickerOption {
                    id: "probe_cycle".into(),
                    label: "health_probe_sec".into(),
                    detail: format!("健康探针间隔（当前 {probe_sec}s，Enter 循环 30s/60s/120s/300s）"),
                    badge: format!("{probe_sec}s"),
                },
            ];
            state.picker = Some(PickerModal {
                kind: PickerKind::ToggleSetting,
                title: "运行时设置".into(),
                hint: "↑↓ 选择 · Enter 切换 · Esc 关闭".into(),
                filter: String::new(),
                options,
                selected: 0,
            });
        }
        Err(e) => state.push_error("读取设置失败", e),
    }
}

async fn handle_keys_command(arg: &str, state: &mut AppState, client: &ApiClient) {
    let tokens: Vec<&str> = arg.split_whitespace().collect();
    if tokens.is_empty() {
        match client.api_keys().await {
            Ok(keys) => {
                if keys.is_empty() {
                    state.push_info(
                        "API Keys",
                        vec!["暂无下游 API Key。用法: /keys create <名称>".into()],
                    );
                } else {
                    let lines = keys
                        .into_iter()
                        .map(|k| {
                            let quota = k
                                .quota_usd
                                .map(|q| format!("${:.2}/${:.2}", k.used_usd, q))
                                .unwrap_or_else(|| format!("${:.2}/∞", k.used_usd));
                            format!(
                                "#{:<3} {:<16} {}…  {:<8} RPM:{:<4} 额度:{}",
                                k.id,
                                truncate(&k.name, 16),
                                k.key_prefix,
                                k.status,
                                k.rpm,
                                quota
                            )
                        })
                        .collect();
                    state.push_info("/v1 API Keys", lines);
                }
            }
            Err(e) => state.push_error("读取 API Keys 失败", e),
        }
        return;
    }

    match tokens[0] {
        "create" if tokens.len() >= 2 => {
            let name = tokens[1..].join(" ");
            match client.create_api_key(&name).await {
                Ok(v) => {
                    let key = v.get("key").and_then(Value::as_str).unwrap_or("(未返回)");
                    state.push_info(
                        "API Key 创建成功（仅显示一次）",
                        vec![
                            format!("名称: {name}"),
                            format!("密钥: {key}"),
                            format!("调用示例: Base URL = {}/v1", client.base_url()),
                        ],
                    );
                }
                Err(e) => state.push_error("创建 API Key 失败", e),
            }
        }
        "revoke" | "rm" | "delete" if tokens.len() >= 2 => {
            let Ok(id) = tokens[1].parse::<i64>() else {
                state.push_error("参数错误", "用法: /keys revoke <数字ID>");
                return;
            };
            match client.delete_api_key(id).await {
                Ok(_) => state.push_info("已吊销 API Key", vec![format!("Key #{id} 已删除。")]),
                Err(e) => state.push_error("删除 API Key 失败", e),
            }
        }
        _ => state.push_error("用法提示", "用法: /keys | /keys create <名称> | /keys revoke <ID>"),
    }
}

pub async fn apply_picker_selection(
    kind: PickerKind,
    option: PickerOption,
    state: &mut AppState,
    client: &ApiClient,
) {
    match kind {
        PickerKind::SelectModel => {
            if option.id == "__auto__" {
                state.pinned_model = None;
                state.push_info("路由模式", vec!["已切换为 auto（智能路由模式）。".into()]);
            } else {
                state.pinned_model = Some(option.id.clone());
                state.push_info("已钉选模型", vec![format!("后续对话将优先使用: {}", option.id)]);
            }
        }
        PickerKind::ProbeModel => {
            probe_and_report(&option.id, state, client).await;
        }
        PickerKind::ResumeSession => match client.load_conversation(&option.id).await {
            Ok(detail) => {
                state.conversation_id = Some(option.id.clone());
                state.conversation_title = Some(detail.title.clone());
                state.transcript.clear();
                state.scroll_from_bottom = 0;
                for msg in detail.messages {
                    if msg.role == "user" {
                        state.last_user_query = Some(msg.content.clone());
                        state.push_entry(TranscriptEntry::User {
                            content: msg.content,
                        });
                    } else if msg.role == "assistant" {
                        let meta_val = msg.meta.unwrap_or(Value::Null);
                        let meta = ResponseMeta {
                            model: meta_val
                                .get("model")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            input_tokens: meta_val
                                .get("input_tokens")
                                .and_then(Value::as_i64)
                                .unwrap_or(0),
                            output_tokens: meta_val
                                .get("output_tokens")
                                .and_then(Value::as_i64)
                                .unwrap_or(0),
                            cost: meta_val
                                .get("cost")
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0),
                            saved_cost: meta_val
                                .get("saved_cost")
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0),
                            duration: meta_val
                                .get("duration")
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0),
                            cache_hit: meta_val
                                .get("cache_hit")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            cache_sim: meta_val.get("cache_sim").and_then(Value::as_f64),
                        };
                        let reasoning = meta_val
                            .get("reasoning")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        state.push_entry(TranscriptEntry::Assistant {
                            content: msg.content,
                            reasoning,
                            reasoning_expanded: None,
                            plan: None,
                            meta,
                            status: MessageStatus::Done,
                        });
                    }
                }
                state.status_hint = format!("已恢复会话「{}」", detail.title);
            }
            Err(e) => state.push_error("加载会话失败", e),
        },
        PickerKind::ToggleSetting => {
            let current = match client.runtime_settings().await {
                Ok(v) => v,
                Err(e) => {
                    state.push_error("读取当前设置失败", e);
                    return;
                }
            };
            let mut health_probe_sec = current
                .get("health_probe_sec")
                .and_then(Value::as_u64)
                .unwrap_or(60);
            let mut shadow_ratio = current
                .get("shadow_ratio")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let mut block_pii = current
                .get("block_pii")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut block_jailbreak = current
                .get("block_jailbreak")
                .and_then(Value::as_bool)
                .unwrap_or(true);

            let summary = match option.id.as_str() {
                "block_pii" => {
                    block_pii = !block_pii;
                    format!("block_pii → {}", if block_pii { "ON" } else { "OFF" })
                }
                "block_jailbreak" => {
                    block_jailbreak = !block_jailbreak;
                    format!(
                        "block_jailbreak → {}",
                        if block_jailbreak { "ON" } else { "OFF" }
                    )
                }
                "shadow_toggle" => {
                    shadow_ratio = if shadow_ratio > 0.0 { 0.0 } else { 0.1 };
                    format!("shadow_ratio → {:.0}%", shadow_ratio * 100.0)
                }
                "probe_cycle" => {
                    health_probe_sec = match health_probe_sec {
                        0..=30 => 60,
                        31..=60 => 120,
                        61..=120 => 300,
                        _ => 30,
                    };
                    format!("health_probe_sec → {health_probe_sec}s")
                }
                _ => return,
            };

            let body = json!({
                "health_probe_sec": health_probe_sec,
                "shadow_ratio": shadow_ratio,
                "block_pii": block_pii,
                "block_jailbreak": block_jailbreak,
            });
            match client.update_runtime_settings(&body).await {
                Ok(_) => state.push_info("设置已更新", vec![summary]),
                Err(e) => state.push_error("更新设置失败", e),
            }
        }
    }
}

pub async fn submit_model_wizard(
    answers: &std::collections::HashMap<String, String>,
    state: &mut AppState,
    client: &ApiClient,
) {
    let name = answers.get("name").cloned().unwrap_or_default();
    let kind = answers
        .get("kind")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s == "local" || s == "cloud")
        .unwrap_or_else(|| "local".into());
    let prov_or_compat = answers
        .get("provider")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let api_base = answers
        .get("api_base")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let api_key = answers
        .get("api_key")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let task_type = answers
        .get("task_type")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let payload = ModelCreatePayload {
        name: name.clone(),
        kind: kind.clone(),
        compat: if kind == "local" {
            prov_or_compat.clone().or_else(|| Some("ollama".into()))
        } else {
            None
        },
        provider: if kind == "cloud" {
            prov_or_compat.or_else(|| Some("openai".into()))
        } else {
            None
        },
        api_base,
        api_key: if kind == "cloud" { api_key } else { None },
        provider_model: Some(name.clone()),
        task_type,
    };

    match client.create_model(&payload).await {
        Ok(_) => state.push_info(
            "模型添加成功",
            vec![format!("已注册 {kind} 模型: {name}。可运行 /model probe {name} 测活。")],
        ),
        Err(e) => state.push_error("添加模型失败", e),
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        s.to_string()
    } else if max_chars > 1 {
        let mut out: String = chars[..max_chars - 1].iter().collect();
        out.push('…');
        out
    } else {
        "…".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_commands_prioritizes_prefix_then_contains() {
        let all = match_commands("/");
        assert_eq!(all.len(), SLASH_COMMANDS.len());

        let m = match_commands("/mod");
        assert!(m.len() >= 2);
        assert_eq!(m[0].name, "/model");
        assert_eq!(m[1].name, "/models");

        let by_desc = match_commands("/预算");
        assert!(by_desc.iter().any(|c| c.name == "/budget"));

        // Subsequence fuzzy match (fzf-style)
        let fuzzy = match_commands(":bg");
        assert_eq!(fuzzy.first().map(|c| c.name), Some("/budget"));
        let fuzzy_m = match_commands("/md");
        assert!(fuzzy_m.iter().any(|c| c.name == "/model"));
    }

    #[test]
    fn resolve_usage_since_converts_relative_shorthands() {
        let now = 1_765_545_600u64;
        assert_eq!(resolve_usage_since("", now), (None, "全部".into()));
        assert_eq!(resolve_usage_since("all", now), (None, "全部".into()));
        assert_eq!(
            resolve_usage_since("today", now),
            (Some((now - 86_400).to_string()), "today".into())
        );
        assert_eq!(
            resolve_usage_since("7d", now),
            (Some((now - 7 * 86_400).to_string()), "7d".into())
        );
        assert_eq!(
            resolve_usage_since("12h", now),
            (Some((now - 12 * 3_600).to_string()), "12h".into())
        );
        assert_eq!(
            resolve_usage_since("2026-12-01", now),
            (Some("2026-12-01".into()), "2026-12-01".into())
        );
    }
}
