//! Axum HTTP server — pure REST API.
//!
//! LLM work is executed through native Rust provider adapters (`ai_client`).
//! No RPC bridge, no stringly-typed dispatch — every endpoint is a typed
//! handler on a real resource path.

use crate::ai_client::{self, ModelSpec};
use crate::config;
use crate::conversations;
use crate::db;
use crate::error::{AppError, Result};
use crate::model_dto;
use crate::models::*;
use crate::pricing;
use crate::router;
use crate::security;
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{middleware, Json, Router};
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};

/// 全局优雅关停信号（由 `/api/shutdown` 或信号处理器触发）。
pub fn shutdown_notify() -> Arc<tokio::sync::Notify> {
    static NOTIFY: OnceLock<Arc<tokio::sync::Notify>> = OnceLock::new();
    Arc::clone(NOTIFY.get_or_init(|| Arc::new(tokio::sync::Notify::new())))
}

const SECONDS_PER_MINUTE: u64 = 60;
const SECONDS_PER_DAY: u64 = 86_400;
const API_KEY_CLEANUP_INTERVAL_SECS: u64 = SECONDS_PER_MINUTE;
const CALIBRATION_INTERVAL_SECS: u64 = SECONDS_PER_DAY;
const DEFAULT_ESTIMATED_INPUT_TOKENS: i64 = 500;
const PROBE_TIMEOUT_SECS: u64 = 20;
const HTTP_REQUEST_TIMEOUT_SECS: u64 = 15;
const HTTP_PROVIDER_TIMEOUT_SECS: u64 = 20;
const BUDGET_FP_TOLERANCE: f64 = 1e-9;
const MIN_PRICE_PER_TOKEN: f64 = 1e-9;
const MAX_PRICE_PER_TOKEN: f64 = 1e-3;

// ── AppState ──

#[derive(Clone)]
pub struct AppState {
    pub children: Arc<Mutex<Children>>,
    pub started_at: std::time::Instant,
    pub db: db::Db,
}

/// 全局时段规则解析器（PRICING-PLAN §3.4）。首次调用时从 provider_zones 表加载，
/// 规则由迁移脚本/overlay 维护，运行期不需要热刷新（校准 job 属 PR-6）。
static ZONES: std::sync::OnceLock<pricing::ZoneResolver> = std::sync::OnceLock::new();
pub fn zone_resolver(db: &db::Db) -> &'static pricing::ZoneResolver {
    ZONES.get_or_init(|| {
        let zr = pricing::ZoneResolver::new();
        if let Ok(zones) = db.list_provider_zones() {
            zr.load(zones);
        }
        zr
    })
}

/// 取请求当前 UTC epoch 秒（失败回落 0，仅影响峰谷系数精度，不影响正确性）
pub fn now_epoch_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 按模型名查 PriceSpec 并计算实际成本（无 PriceSpec → 0，本地/未登记模型）。
/// 返回 (act_cost, act_input_cost, zone_multiplier)——C2 输入侧分项随行。
pub(crate) fn priced_usage(
    db: &db::Db,
    provider: &str,
    model: &str,
    usage: &pricing::UsageDetail,
) -> (f64, f64, f64) {
    match db.get_price_spec(provider, model) {
        Ok(Some(ps)) if ps.stale_reason.as_deref() != Some("invalid_cost") => {
            let zr = zone_resolver(db);
            let t = now_epoch_secs();
            (
                ps.actual_cost(usage, t, zr),
                ps.actual_input_cost(usage, t, zr),
                ps.zone_multiplier(t, zr),
            )
        }
        _ => match db.find_model(model, false) {
            Ok(m) if m.input_cost_per_token > 0.0 && m.output_cost_per_token > 0.0 => (
                m.calculate_cost(usage.prompt_tokens, usage.completion_tokens),
                usage.prompt_tokens as f64 * m.input_cost_per_token,
                1.0,
            ),
            _ => (0.0, 0.0, 1.0),
        },
    }
}

/// P0-4 fail-closed：把管理面暴露到非环回地址是显式决策，必须已配置
/// 至少一个 API Key（/v1 的 bearer 鉴权与 /api 的远程拒绝条件），否则
/// 拒绝启动而不是静默开放无鉴权的局域网端口。
pub fn non_loopback_bind_permitted(is_loopback_bind: bool, has_api_keys: bool) -> bool {
    is_loopback_bind || has_api_keys
}

pub(crate) fn model_has_price(db: &db::Db, model: &Model) -> Result<bool> {
    if model.is_local() || (model.input_cost_per_token > 0.0 && model.output_cost_per_token > 0.0) {
        return Ok(true);
    }
    Ok(db
        .get_price_spec(model.provider_name(), &model.name)?
        .is_some_and(|price| price.stale_reason.as_deref() != Some("invalid_cost")))
}

#[derive(Default)]
pub struct Children {
    pub api: Option<std::process::Child>,
    pub ollama: Option<std::process::Child>,
}

impl AppState {
    pub fn new() -> Result<Self> {
        Ok(Self {
            children: Arc::new(Mutex::new(Children::default())),
            started_at: std::time::Instant::now(),
            db: db::Db::new(config::db_path())?,
        })
    }
}

// ── Error → response ──

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status =
            StatusCode::from_u16(self.status_code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, Json(json!({ "error": self.to_string() }))).into_response()
    }
}

// ── DTOs ──

#[derive(Debug, Deserialize)]
struct ChatBody {
    #[serde(default)]
    model: Option<String>,
    messages: Vec<Value>,
    #[serde(default)]
    sr_domain: Option<String>,
    /// PR-5 §5.2 会话亲和：当请求属于某 conversation 时带上，路由据此粘上一轮所用模型。
    #[serde(default)]
    conversation_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OrchestrateBody {
    query: String,
    #[serde(default)]
    history: Vec<Value>,
    #[serde(default)]
    _sr_domain: Option<String>,
    /// Server-side context building: when present, history is loaded from the
    /// conversation store (SQLite) and the client-sent `history` is ignored.
    #[serde(default)]
    conversation_id: Option<String>,
    /// Optional model pinning for the `general` role. When set to a registered,
    /// active model name, the general/sub-task default role uses it directly
    /// (bypasses plan() scoring); otherwise fall back to auto plan().
    #[serde(default)]
    model: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MessageAppend {
    role: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    meta: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct MessageUpdate {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    meta: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ConversationSave {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    messages: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct ConversationRename {
    #[serde(default)]
    title: String,
}

// ── Health / UI ──

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "version": "2.0.0" }))
}

#[derive(Deserialize)]
struct RuntimeSettingsUpdate {
    health_probe_sec: u64,
    shadow_ratio: f64,
    block_pii: Option<bool>,
    block_jailbreak: Option<bool>,
}

async fn runtime_settings(State(state): State<AppState>) -> Json<Value> {
    let (block_pii, block_jailbreak) = security::policy(&state.db);
    Json(json!({
        "health_probe_sec": config::health_probe_sec(&state.db),
        "shadow_ratio": config::shadow_ratio(&state.db),
        "block_pii": block_pii,
        "block_jailbreak": block_jailbreak,
    }))
}

async fn update_runtime_settings(
    State(state): State<AppState>,
    Json(body): Json<RuntimeSettingsUpdate>,
) -> Result<Json<Value>> {
    if !(5..=86400).contains(&body.health_probe_sec) {
        return Err(AppError::InvalidRequest(
            "健康探测间隔必须在 5～86400 秒之间".into(),
        ));
    }
    if !body.shadow_ratio.is_finite() || !(0.0..=1.0).contains(&body.shadow_ratio) {
        return Err(AppError::InvalidRequest(
            "影子采样比例必须在 0～1 之间".into(),
        ));
    }
    state
        .db
        .set_setting("health.probe_sec", &body.health_probe_sec.to_string())?;
    state
        .db
        .set_setting("routing.shadow_ratio", &body.shadow_ratio.to_string())?;
    if let Some(value) = body.block_pii {
        state
            .db
            .set_setting("security.block_pii", &value.to_string())?;
    }
    if let Some(value) = body.block_jailbreak {
        state
            .db
            .set_setting("security.block_jailbreak", &value.to_string())?;
    }
    Ok(runtime_settings(State(state)).await)
}

// ── Models ──

#[derive(Deserialize)]
struct ModelListQuery {
    active_only: Option<bool>,
}

#[cfg(test)]
mod model_list_query_tests {
    use super::ModelListQuery;
    use axum::{extract::Query, http::Uri};

    #[test]
    fn active_only_parses_url_boolean() {
        let uri: Uri = "/api/models?active_only=false".parse().unwrap();
        let Query(q) = Query::<ModelListQuery>::try_from_uri(&uri).unwrap();
        assert_eq!(q.active_only, Some(false));

        let uri: Uri = "/api/models".parse().unwrap();
        let Query(q) = Query::<ModelListQuery>::try_from_uri(&uri).unwrap();
        assert_eq!(q.active_only, None);
    }
}

async fn list_models(
    State(state): State<AppState>,
    Query(q): Query<ModelListQuery>,
) -> Result<Json<Value>> {
    let active_only = q.active_only.unwrap_or(true);
    let checked_at = state.db.list_model_health_checks()?;
    let dtos: Vec<Value> = state
        .db
        .list_models(active_only)?
        .iter()
        .map(|model| {
            let mut dto = serde_json::to_value(model_dto::ModelDto::from(model))?;
            dto["health_checked_at"] = json!(checked_at.get(&model.name));
            Ok(dto)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Json(json!({ "models": dtos })))
}

async fn register_model(
    State(state): State<AppState>,
    Json(c): Json<model_dto::ModelCreate>,
) -> Result<Json<Value>> {
    let m = Model::try_from(c)?;
    state.db.insert_model(&m)?;
    let saved = state.db.find_model(&m.name, true)?;
    Ok(Json(json!({ "id": saved.id, "name": m.name })))
}

async fn get_model(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<model_dto::ModelDto>> {
    Ok(Json(model_dto::ModelDto::from(
        &state.db.find_model(&name, true)?,
    )))
}

async fn update_model(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(patch): Json<model_dto::ModelPatch>,
) -> Result<Json<Value>> {
    let existing = state.db.find_model(&name, false)?;
    let after = patch.resolve_against(&existing)?;
    state.db.upsert_model(&after)?;
    Ok(Json(json!({ "updated": true })))
}

async fn delete_model(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<Value>> {
    state.db.find_model(&name, false)?;
    state.db.deactivate_model(&name)?;
    Ok(Json(json!({ "deleted": true })))
}

/// Manual, billable one-token connectivity check; never routes to another model.
async fn probe_model(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<Value>> {
    let model = state.db.find_model(&name, true)?;
    if matches!(model.backend, Backend::Cloud { .. })
        && config::api_key_for(model.api_key_env()).is_empty()
    {
        return Err(AppError::InvalidRequest("模型未配置可用的 API Key".into()));
    }
    if crate::health::current_state(&name) == "unknown" && model.health_state != "unknown" {
        crate::health::seed_state(&state.db, &name, &model.health_state);
    }
    let started = std::time::Instant::now();
    let spec = ModelSpec::from(&model);
    let probe_msg = json!({"role":"user","content":"ping"});
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(PROBE_TIMEOUT_SECS),
        ai_client::chat(&spec, &[probe_msg], 1, 0.0, None),
    )
    .await;
    let (ok, detail) = match result {
        Ok(Ok(reply)) => {
            crate::probe::record_probe_usage(&state.db, &model, &reply.usage, false);
            (true, "调用成功".to_string())
        }
        Ok(Err(error)) => {
            crate::probe::record_probe_failure(&state.db, &model);
            (false, error.to_string())
        }
        Err(_) => {
            crate::probe::record_probe_failure(&state.db, &model);
            (false, "探测超时（20 秒）".to_string())
        }
    };
    let health_state = crate::health::record_outcome(&state.db, &name, ok);
    state.db.set_model_health(&name, &health_state)?;
    Ok(Json(json!({
        "ok": ok,
        "detail": detail,
        "health_state": health_state,
        "latency_ms": started.elapsed().as_millis(),
    })))
}

// ── Usage / Budgets ──

/// P2-16：`/api/usage?since=` 不再原样透传任意字符串。
/// 接受三类输入并归一化：ISO 日期(`YYYY-MM-DD`)、完整 ISO 时间戳、
/// Unix 秒（数字，转成与 `CURRENT_TIMESTAMP` 同格式的 UTC 串）。
/// 其他输入一律 400，避免异常比较结果。
fn validated_since(raw: Option<&str>) -> Result<Option<String>> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if s.len() > 32 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AppError::InvalidRequest("since 参数格式无效".into()));
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        let secs: i64 = s
            .parse()
            .map_err(|_| AppError::InvalidRequest("since 参数超出 Unix 时间范围".into()))?;
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        // civil-from-days（proleptic Gregorian；usage created_at 是 UTC CURRENT_TIMESTAMP）
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if m <= 2 { y + 1 } else { y };
        return Ok(Some(format!(
            "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
            rem / 3_600,
            rem % 3_600 / 60,
            rem % 60
        )));
    }
    // ISO 形式兜底校验：年-月-日结构 + 合法月日 + 余部仅允许时间/时区字符
    let bytes = s.as_bytes();
    let month: u32 = s.get(5..7).and_then(|v| v.parse().ok()).unwrap_or(0);
    let day: u32 = s.get(8..10).and_then(|v| v.parse().ok()).unwrap_or(0);
    let date_ok = bytes.len() >= 10
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && (1..=12).contains(&month)
        && (1..=31).contains(&day);
    let remainder_ok = bytes.len() >= 10
        && bytes[10..].iter().all(|c| {
            matches!(
                *c,
                b'0'..=b'9' | b'T' | b't' | b'Z' | b'z' | b':' | b'.' | b'+' | b'-'
            )
        });
    if !date_ok || !remainder_ok {
        return Err(AppError::InvalidRequest(
            "since 需为 YYYY-MM-DD、ISO 时间戳或 Unix 秒".into(),
        ));
    }
    Ok(Some(s.to_string()))
}

async fn get_usage(State(state): State<AppState>, Query(q): Query<Value>) -> Result<Json<Value>> {
    let model_name = q.get("model_name").and_then(|v| v.as_str());
    let user_id = q.get("user_id").and_then(|v| v.as_str());
    let since = validated_since(q.get("since").and_then(|v| v.as_str()))?;
    let stats = state
        .db
        .get_usage_stats(model_name, user_id, since.as_deref())?;
    let total = state
        .db
        .get_total_spend(user_id, model_name, since.as_deref())?;
    let total_cache_saved: f64 = stats.iter().map(|s| s.cache_saved).sum();
    Ok(Json(
        json!({ "usage": stats, "total_spend": total, "total_cache_saved": total_cache_saved }),
    ))
}

// ── B2（N3.c 收尾）：账单对账徽标 ──

/// 读取 `bill_reconcile.py --save` 落盘的对账报告（`<data_dir>/reconcile_last.json`），
/// 投影成 UsagePage「已对账」徽标需要的最小字段。
/// 报告是脚本离线产物：文件缺失/损坏/字段缺失一律 `reconciled=false`，不报错。
pub(crate) fn read_reconcile_report(path: &std::path::Path) -> Value {
    let not_reconciled = json!({
        "reconciled": false, "verdict": "", "generated_at": "",
        "dev_pct": null, "models_matched": 0, "models_ok": 0
    });
    let Ok(text) = std::fs::read_to_string(path) else {
        return not_reconciled;
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return not_reconciled;
    };
    let total = v.get("total").cloned().unwrap_or_default();
    let verdict = total
        .get("verdict")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    json!({
        "reconciled": verdict == "已对账",
        "verdict": verdict,
        "generated_at": v.get("generated_at").and_then(|x| x.as_str()).unwrap_or(""),
        "dev_pct": total.get("dev_pct").and_then(|x| x.as_f64()),
        "models_matched": total.get("models_matched").and_then(|x| x.as_i64()).unwrap_or(0),
        "models_ok": total.get("models_ok").and_then(|x| x.as_i64()).unwrap_or(0),
    })
}

async fn reconcile_report() -> Result<Json<Value>> {
    let path = crate::config::data_dir().join("reconcile_last.json");
    Ok(Json(read_reconcile_report(&path)))
}

async fn list_budgets(State(state): State<AppState>) -> Result<Json<Value>> {
    Ok(Json(json!({ "budgets": state.db.list_budgets()? })))
}

async fn set_budget(State(state): State<AppState>, Json(req): Json<Budget>) -> Result<Json<Value>> {
    state.db.upsert_budget(&db::BudgetInput {
        scope: &req.scope,
        scope_id: &req.scope_id,
        max_budget: req.max_budget,
        duration: &req.duration,
        scope_task_type: req.scope_task_type.as_deref(),
        soft_limit_ratio: req.soft_limit_ratio,
        action_on_exceed: req.action_on_exceed.as_deref(),
    })?;
    Ok(Json(json!({ "set": true })))
}

async fn delete_budget(
    State(state): State<AppState>,
    Query(q): Query<Value>,
) -> Result<Json<Value>> {
    let scope = q.get("scope").and_then(|v| v.as_str()).unwrap_or("");
    let scope_id = q.get("scope_id").and_then(|v| v.as_str()).unwrap_or("");
    let deleted = state.db.delete_budget(scope, scope_id)?;
    Ok(Json(json!({ "deleted": deleted })))
}

#[derive(Deserialize)]
struct BudgetCheckQuery {
    scope: String,
    scope_id: String,
    prospective_cost: Option<f64>,
}

#[cfg(test)]
mod budget_query_tests {
    use super::BudgetCheckQuery;
    use axum::{extract::Query, http::Uri};

    #[test]
    fn prospective_cost_is_a_number() {
        let uri: Uri = "/api/budgets/check?scope=user&scope_id=test&prospective_cost=1.25"
            .parse()
            .unwrap();
        let Query(q) = Query::<BudgetCheckQuery>::try_from_uri(&uri).unwrap();
        assert_eq!(q.prospective_cost, Some(1.25));
    }
}

async fn check_budget(
    State(state): State<AppState>,
    Query(q): Query<BudgetCheckQuery>,
) -> Result<Json<Value>> {
    let scope = q.scope.as_str();
    let scope_id = q.scope_id.as_str();
    let prospective = q.prospective_cost.unwrap_or(0.0);
    if !prospective.is_finite() || prospective < 0.0 {
        return Err(AppError::InvalidRequest(
            "prospective_cost 必须是非负有限数字".into(),
        ));
    }
    let budget = state.db.get_budget(scope, scope_id)?;
    let (within, spent) = match &budget {
        Some(b) => {
            let spent = state.db.get_total_spend(
                if scope == "user" {
                    Some(scope_id)
                } else {
                    None
                },
                if scope == "model" {
                    Some(scope_id)
                } else {
                    None
                },
                None,
            )?;
            // P2-9：边界比较加 ulp 级容差——0.1+0.2<=0.3 这类 fp 尾差会误拒请求。
            (
                spent + prospective <= b.max_budget + BUDGET_FP_TOLERANCE,
                spent,
            )
        }
        None => (true, 0.0),
    };
    Ok(Json(
        json!({ "within_budget": within, "budget": budget, "spent": spent }),
    ))
}

// ── Stats ──

async fn get_stats(State(state): State<AppState>) -> Result<Json<Value>> {
    Ok(Json(json!({
        "model_count": state.db.list_models(true)?.len(),
        "total_spend": state.db.get_total_spend(None, None, None)?,
        "model_spend": state.db.get_usage_stats(None, None, None)?,
        "routing_stats": {},
        "cache_enabled": true,
    })))
}

// ── Conversations ──

async fn list_conversations(State(state): State<AppState>) -> Result<Json<Value>> {
    Ok(Json(
        json!({ "conversations": conversations::list(&state.db)? }),
    ))
}

async fn get_conversation(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    Ok(Json(conversations::load(&state.db, &id)?))
}

async fn save_conversation(
    State(state): State<AppState>,
    Json(req): Json<ConversationSave>,
) -> Result<Json<Value>> {
    let id = conversations::save_or_create(&state.db, &req.id, &req.title, &req.messages)?;
    Ok(Json(json!({ "id": id, "saved": true })))
}

async fn delete_conversation(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    conversations::delete(&state.db, &id)?;
    Ok(Json(json!({ "deleted": true })))
}

async fn rename_conversation(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ConversationRename>,
) -> Result<Json<Value>> {
    conversations::rename(&state.db, &id, &req.title)?;
    Ok(Json(json!({ "id": id, "renamed": true })))
}

/// Append a single message (phase 1 of two-phase persistence — the user
/// message and the assistant placeholder land on disk BEFORE the LLM call).
async fn append_conversation_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<MessageAppend>,
) -> Result<Json<Value>> {
    let role = req.role.trim().to_string();
    if role != "user" && role != "assistant" {
        return Err(AppError::InvalidRequest(format!(
            "role must be 'user' or 'assistant', got '{role}'"
        )));
    }
    // Defense-in-depth: run the same PII/jailbreak rules the chat path uses on
    // user content that is about to be persisted (append bypasses the
    // orchestrate-time check only for assistant placeholders, which are empty).
    let content = if role == "user" && !req.content.is_empty() {
        let (block_pii, block_jailbreak) = security::policy(&state.db);
        let sec = security::check(&req.content, block_pii, block_jailbreak);
        if sec.blocked {
            return Err(AppError::InvalidRequest(format!(
                "blocked: {}",
                sec.block_reason
            )));
        }
        sec.processed_text
    } else {
        req.content
    };
    let (conv_id, seq) =
        conversations::append_message(&state.db, &id, &role, &content, req.meta.as_ref())?;
    Ok(Json(json!({ "id": conv_id, "seq": seq, "appended": true })))
}

/// Fill in / update an existing message (phase 2 — assistant reply + metadata
/// after the stream completes, error text on failure).
async fn update_conversation_message(
    State(state): State<AppState>,
    Path((id, seq)): Path<(String, i64)>,
    Json(req): Json<MessageUpdate>,
) -> Result<Json<Value>> {
    conversations::update_message(
        &state.db,
        &id,
        seq,
        req.content.as_deref(),
        req.meta.as_ref(),
    )?;
    Ok(Json(json!({ "id": id, "seq": seq, "updated": true })))
}

// ── Chat / Orchestrate (SSE) ──

/// P3：按 `primary` + `fallback_chain` 顺序故障转移的入参。
pub(crate) struct FailoverRequest<'a> {
    pub models: &'a [Model],
    pub task_type: &'a str,
    pub primary: &'a str,
    pub fallback_chain: &'a [String],
    pub messages: &'a [Value],
    pub max_tokens: i64,
    pub temperature: f64,
    /// CONTEXT-PLAN Phase 4：两层缓存装配（chat 主路径 Some，probe/shadow/代理 None）
    pub cache: Option<ai_client::ChatCacheCtx<'a>>,
}

/// P3：按 `primary` + `fallback_chain` 顺序故障转移。成功即返回，对失败模型打健康哨点；
/// 只有实际「跳升」到下一个候选时才给失败模型记 Escalation 成效信号（降级已有代价）。
pub(crate) async fn chat_with_failover(
    db: &db::Db,
    req: FailoverRequest<'_>,
) -> Result<(ai_client::ChatResult, String)> {
    let FailoverRequest {
        models,
        task_type,
        primary,
        fallback_chain,
        messages,
        max_tokens,
        temperature,
        cache,
    } = req;
    let mut try_names: Vec<String> = Vec::with_capacity(1 + fallback_chain.len());
    try_names.push(primary.to_string());
    try_names.extend(fallback_chain.iter().cloned());
    try_names.dedup();

    let mut first_err: Option<AppError> = None;
    let mut idx = 0usize;
    while idx < try_names.len() {
        let name = &try_names[idx];
        let Some(m) = models.iter().find(|m| m.name == *name) else {
            idx += 1;
            continue;
        };
        let spec = ModelSpec::from(m);
        match ai_client::chat(&spec, messages, max_tokens, temperature, cache.as_ref()).await {
            Ok(res) => {
                crate::health::record_outcome(db, name, true);
                // 跳升到非主选：给所有先前失败模型记一次 escalation（副作用小，但真实代价信号）
                for failed in try_names.iter().take(idx) {
                    if failed != name {
                        let _ = db.upsert_model_task_score_signal(
                            failed,
                            task_type,
                            QualitySignalKind::Escalation,
                        );
                    }
                }
                return Ok((res, name.clone()));
            }
            Err(e) => {
                // 客户端参数错误（HTTP 400）不应拉低全局模型健康状态
                if !matches!(
                    e,
                    AppError::Provider(crate::error::ProviderError::InvalidRequest { .. })
                ) {
                    crate::health::record_outcome(db, name, false);
                }
                if first_err.is_none() {
                    first_err = Some(e);
                }
                idx += 1;
            }
        }
    }
    Err(first_err.unwrap_or_else(|| AppError::AiService("所有候选模型均调用失败".into())))
}

/// 消息形状边界校验（chat 主路径与 OpenAI 代理共用）。
/// role 白名单对齐 OpenAI 契约；content 允许字符串/多模态分段数组/缺省。
pub(crate) fn validate_messages(messages: &[Value]) -> std::result::Result<(), String> {
    const ROLES: [&str; 4] = ["system", "user", "assistant", "tool"];
    if messages.is_empty() {
        return Err("messages 不能为空：请至少提供一条 user 消息".into());
    }
    for (i, m) in messages.iter().enumerate() {
        let role = m.get("role").and_then(|r| r.as_str()).unwrap_or("");
        if !ROLES.contains(&role) {
            return Err(format!(
                "messages[{i}] 的 role '{role}' 非法：仅支持 system/user/assistant/tool"
            ));
        }
        if let Some(c) = m.get("content") {
            if !(c.is_string() || c.is_array() || c.is_null()) {
                let kind = if c.is_object() {
                    "object"
                } else {
                    "number/bool"
                };
                return Err(format!(
                    "messages[{i}] 的 content 类型非法（{kind}）：应为字符串或多模态分段数组"
                ));
            }
        }
    }
    Ok(())
}

async fn send_sse(tx: &tokio::sync::mpsc::Sender<String>, payload: Value) -> bool {
    tx.send(format!("data: {payload}\n\n")).await.is_ok()
}

async fn chat_stream(State(state): State<AppState>, Json(req): Json<ChatBody>) -> Response {
    // 边界校验（习惯③）：畸形 messages 此前穿透到 litellm 才报英文原生错误，
    // 非法组合止步于 HTTP/SSE 边界
    if let Err(msg) = validate_messages(&req.messages) {
        return sse_error(&msg);
    }
    let (block_pii, block_jailbreak) = security::policy(&state.db);
    let (sec, processed_messages) =
        security::check_messages(&req.messages, block_pii, block_jailbreak);
    if sec.blocked {
        return blocked_response(&sec);
    }
    let user_text = sec.processed_text.clone();

    // Routing: regex tier + domain enhancement + plan() scoring (P0.d)
    let models = match state.db.list_models(true) {
        Ok(m) => m,
        Err(e) => return err_response(e),
    };
    let classifier = pick_classifier(&models);
    let sr_domain = req.sr_domain.clone().unwrap_or_default();
    let route_start = std::time::Instant::now();
    // PR-5 §5.2：会话亲和——从会话最近一次落库取「上一轮所用模型」传给路由（仅缓存敏感通道粘）。
    let last_model = req
        .conversation_id
        .as_deref()
        .and_then(|cid| state.db.recent_conversation_model(cid).ok().flatten());
    let routing = router::route(
        &state.db,
        req.model.as_deref().unwrap_or("auto"),
        &user_text,
        classifier.as_ref(),
        last_model.as_deref(),
        req.conversation_id.as_deref(), // B15：会话级缓存感知粘性证据来源
        &sr_domain,                     // P2-9：领域增强在 plan 前完成
    )
    .await;

    // P0.d：路由结果必须落在注册表内；direct 未注册 / plan 无候选 → 明确报错，
    // 不再伪造空 spec 继续调用。
    match models.iter().find(|m| m.name == routing.model) {
        Some(model) => match model_has_price(&state.db, model) {
            Ok(true) => {}
            Ok(false) => return sse_error("云模型价格未知：请先在定价页录入价格"),
            Err(error) => return err_response(error),
        },
        None => {
            let detail = if let Some(d) = routing.method.strip_prefix("plan_error:") {
                format!("路由失败：{d}")
            } else {
                format!("模型 '{}' 未注册或未启用，请先在模型页添加", routing.model)
            };
            return sse_error(&detail);
        }
    };

    // 审计落库（P0.c/P0.d）：决策快照 + 耗时；outcome 在调用完成后回填
    let routing_ms = route_start.elapsed().as_secs_f64() * 1000.0;
    let request_id = format!(
        "chat-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    let decision_id = if routing.method != "direct" {
        let signals_json = serde_json::to_string(&json!({
            "method": routing.method,
            "sr_domain": sr_domain,
            "budget_tier": routing.budget_tier,
        }))
        .unwrap_or_default();
        let candidates_json = serde_json::to_string(&routing.fallback_chain).unwrap_or_default();
        state
            .db
            .insert_routing_decision(&db::RoutingDecisionRecord {
                request_id: &request_id,
                task_type: &routing.task_type,
                band: &routing.band,
                signals_json: &signals_json,
                candidates_json: &candidates_json,
                selected: &routing.model,
                fallback_chain: &routing.fallback_chain.join(","),
                routing_ms,
            })
            .unwrap_or(0)
    } else {
        0
    };

    // routing 会在 head 的 json! 中被 move，先取出落库需要的字段
    let routing_task_type = routing.task_type.clone();
    // C2：plan 路径的主选输入侧事前估算（direct/错误为 0）
    let routing_est_input_cost = routing.est_input_cost;

    let head = format!(
        "data: {}\n\n",
        json!({
            "routing": routing,
            "security": { "domain": sec.domain, "domain_method": sec.domain_method, "pii": sec.pii }
        })
    );

    let mut names = vec![routing.model.clone()];
    names.extend(routing.fallback_chain.clone());
    names.dedup();
    let mut selected = None;
    let mut first_error = None;
    for name in names {
        let Some(model) = models.iter().find(|m| m.name == name) else {
            continue;
        };
        let spec = ModelSpec::from(model);
        let cache_dir = config::data_dir();
        let cache = ai_client::ChatCacheCtx {
            conversation_id: req.conversation_id.as_deref().unwrap_or(""),
            cache_dir: &cache_dir,
        };
        match ai_client::chat_stream(&spec, &processed_messages, 500, 0.3, Some(&cache)).await {
            Ok(stream) => {
                selected = Some((model.clone(), stream));
                break;
            }
            Err(e) => {
                if !matches!(
                    e,
                    AppError::Provider(crate::error::ProviderError::InvalidRequest { .. })
                ) {
                    crate::health::record_outcome(&state.db, &name, false);
                }
                if first_error.is_none() {
                    first_error = Some(e.to_string());
                }
            }
        }
    }
    let Some((selected_model, mut provider_stream)) = selected else {
        return sse_error(&first_error.unwrap_or_else(|| "所有候选模型均调用失败".into()));
    };
    let used_model = selected_model.name.clone();
    let provider = selected_model.provider_name().to_string();
    let db = state.db.clone();
    let models_for_shadow = models.clone();
    let conversation_id = req.conversation_id.clone();
    let estimated_input_tokens: i64 = processed_messages
        .iter()
        .map(|m| crate::context::message_tokens(m) as i64)
        .sum();
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(64);
    if tx.send(head).await.is_err() {
        return sse_error("客户端已断开");
    }
    tokio::spawn(async move {
        use futures::StreamExt;
        let started = std::time::Instant::now();
        let mut content = String::new();
        let mut reasoning = String::new();
        let mut usage = pricing::UsageDetail::default();
        let mut cache_hit = false;
        let mut stream_error = None;
        let mut disconnected = false;
        let mut completed = false;
        while let Some(item) = provider_stream.next().await {
            match item {
                Ok(crate::providers::StreamEvent::CacheHit) => cache_hit = true,
                Ok(crate::providers::StreamEvent::Content(delta)) => {
                    content.push_str(&delta);
                    if !send_sse(&tx, json!({"chunk":delta})).await {
                        disconnected = true;
                        break;
                    }
                }
                Ok(crate::providers::StreamEvent::Reasoning(delta)) => reasoning.push_str(&delta),
                Ok(crate::providers::StreamEvent::Usage(value)) => usage = value,
                Ok(crate::providers::StreamEvent::Done) => {
                    completed = true;
                    break;
                }
                Err(e) => {
                    stream_error = Some(e.to_string());
                    break;
                }
            }
        }
        let partial = stream_error.is_some() || disconnected || !completed;
        if partial
            || (usage.prompt_tokens <= 0 && estimated_input_tokens > 0)
            || (usage.completion_tokens <= 0 && !content.is_empty())
        {
            usage.field_missing = true;
            if usage.prompt_tokens <= 0 {
                usage.prompt_tokens = estimated_input_tokens;
            }
            if usage.completion_tokens <= 0 {
                usage.completion_tokens = crate::context::count_tokens(&content) as i64;
            }
        }
        if stream_error.is_some() && content.is_empty() && !cache_hit {
            crate::health::record_outcome(&db, &used_model, false);
        } else if !partial && !cache_hit {
            crate::health::record_outcome(&db, &used_model, true);
        }
        if decision_id > 0 {
            if let Err(error) = db.update_routing_decision_outcome(
                decision_id,
                if partial { "partial" } else { "success" },
            ) {
                crate::logging::error("stream", &format!("update decision failed: {error}"));
            }
        }
        let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
        let (uncached_cost, uncached_input_cost, zm) =
            priced_usage(&db, &provider, &used_model, &usage);
        let act_cost = if cache_hit { 0.0 } else { uncached_cost };
        let act_input_cost = if cache_hit { 0.0 } else { uncached_input_cost };
        let cache_saved_cost = if cache_hit { uncached_cost } else { 0.0 };
        if let Err(error) = db.insert_usage(&db::UsageRecord {
            model_name: &used_model,
            user_id: "default",
            input_tokens: usage.prompt_tokens,
            output_tokens: usage.completion_tokens,
            cost: act_cost,
            task_type: Some(&routing_task_type),
            cache_hit,
            latency_ms: Some(latency_ms),
            request_id: Some(&request_id),
            extra: Some(db::UsageExtra {
                cached_tokens: usage.cached_tokens,
                reasoning_tokens: usage.reasoning_tokens,
                est_cost: 0.0,
                act_cost,
                zone_multiplier: zm,
                conversation_id,
                field_missing: usage.field_missing,
                cache_saved_cost,
                api_source: None,
                est_input_cost: routing_est_input_cost,
                act_input_cost,
            }),
        }) {
            crate::logging::error("stream", &format!("usage persistence failed: {error}"));
        }
        if !cache_hit && !partial {
            if let Err(error) = db.upsert_model_task_score_signal(
                &used_model,
                &routing_task_type,
                QualitySignalKind::Success,
            ) {
                crate::logging::error("stream", &format!("quality signal failed: {error}"));
            }
        }
        if !cache_hit && !partial {
            maybe_shadow_sample(
                db.clone(),
                models_for_shadow,
                routing_task_type.clone(),
                user_text,
            );
        }
        if let Some(detail) = stream_error {
            let _ = send_sse(&tx, json!({"error":true,"detail":detail})).await;
        } else if !disconnected && !completed {
            let _ = send_sse(&tx, json!({"error":true,"detail":"模型流提前结束"})).await;
        } else if !disconnected {
            send_sse(&tx,json!({"done":true,"content":content,"model":used_model,"cost":act_cost,"input_tokens":usage.prompt_tokens,"output_tokens":usage.completion_tokens,"cached_tokens":usage.cached_tokens,"cache_hit":cache_hit,"cache_saved_cost":cache_saved_cost,"reasoning":if reasoning.is_empty(){None}else{Some(reasoning)}})).await;
        }
    });
    let body = Body::from_stream(futures::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|s| (Ok::<_, std::io::Error>(bytes::Bytes::from(s)), rx))
    }));
    Response::builder()
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream"),
        )
        .body(body)
        .unwrap()
}

async fn orchestrate_stream(
    State(state): State<AppState>,
    Json(req): Json<OrchestrateBody>,
) -> Response {
    let (block_pii, block_jailbreak) = security::policy(&state.db);
    let sec = security::check(&req.query, block_pii, block_jailbreak);
    if sec.blocked {
        return blocked_response(&sec);
    }
    let safe_query = sec.processed_text;

    let models = match state.db.list_models(true) {
        Ok(m) => m,
        Err(e) => return err_response(e),
    };
    // P2-11：客户端直传 history（无 conversation_id 的 legacy 路径）设硬上限，
    // 防 2 MiB body × 并发的内存放大与 summary prompt 膨胀；服务端会话路径
    // 自带滚动摘要，不受影响。
    const MAX_CLIENT_HISTORY: usize = 200;
    if req.history.len() > MAX_CLIENT_HISTORY {
        return err_response(AppError::InvalidRequest(format!(
            "history 超过 {MAX_CLIENT_HISTORY} 条上限（当前 {}），请改用 conversation_id 或精简历史",
            req.history.len()
        )));
    }
    let specs: Vec<ModelSpec> = models.iter().map(ModelSpec::from).collect();
    // Semantic cache dir. The Rust SemanticCache (FastEmbed) downloads the
    // quantized MiniLM model on first embed and bypasses on failure, so
    // passing a path here never blocks the chat path.
    // Server-side context building: load history + rolling summary from the
    // conversation store. Client-sent `history` is the legacy fallback (CLI/TUI).
    let (history, conversation_id, summary, summary_upto) = match &req.conversation_id {
        Some(cid) => {
            let h = match conversations::load_history_for_orchestrate(&state.db, cid, &safe_query) {
                Ok(h) => h,
                Err(e) => return err_response(e),
            };
            let (s, upto) = conversations::get_summary(&state.db, cid).unwrap_or((None, 0));
            (h, Some(cid.clone()), s, upto)
        }
        None => (req.history.clone(), None, None, 0),
    };

    // P0.f: Rust 统一决策。每个编排角色各做一次 plan()；
    // 失败回落 models 首模型（无硬编码字面量）。
    // 若客户端显式 `model` 钉住某已启用模型，则 general（含子任务默认）直接用
    // 该模型（绕过评分，用于推理模型直连等场景）；decompose/aggregate 仍走 plan()。
    let pinned_general = req
        .model
        .as_deref()
        .filter(|m| models.iter().any(|mdl| mdl.name == *m))
        .map(|m| m.to_string());
    let routable_models: Vec<Model> = models
        .iter()
        .filter(|m| {
            !matches!(m.backend, Backend::Cloud { .. })
                || !config::api_key_for(m.api_key_env()).is_empty()
        })
        .cloned()
        .collect();
    let role_model = |role: &str| -> String {
        if role == "general" {
            if let Some(p) = pinned_general.as_deref() {
                return p.to_string();
            }
        }
        router::plan_decision(&state.db, role, &routable_models)
            .ok()
            .map(|o| o.primary)
            .or_else(|| routable_models.first().map(|m| m.name.clone()))
            .unwrap_or_default()
    };
    let assignments = json!({
        "general": role_model("general"),
        "decompose": role_model("decompose"),
        "aggregate": role_model("aggregate"),
    });

    // Provider-independent preprocessing (context window, complexity decision)
    // now belongs to Rust; the assigned model is called through the native
    // provider adapters.
    const LIGHT_SYSTEM: &str = "你是一个专业的AI助手。请认真完成以下任务。请结合对话上下文回答。";
    let mut rust_context = crate::context::build_context(
        &safe_query,
        &history,
        summary.as_deref().unwrap_or(""),
        summary_upto.max(0) as usize,
        LIGHT_SYSTEM,
        crate::context::context_budget(),
    );
    let rust_is_complex = crate::orchestrator::is_complex(&safe_query);

    // Rolling-summary policy and persistence live in Rust; the assigned model
    // call goes through the native provider adapters.
    if rust_context.stats.needs_summary {
        let end = rust_context.stats.dropped.min(history.len());
        let start = rust_context.summary_upto.min(end);
        if start < end {
            if let Some(summary_model) = assignments
                .get("decompose")
                .and_then(Value::as_str)
                .and_then(|name| specs.iter().find(|spec| spec.name == name))
            {
                if let Ok(new_summary) =
                    ai_client::summarize(summary_model, &rust_context.summary, &history[start..end])
                        .await
                {
                    if !new_summary.is_empty() {
                        rust_context = crate::context::build_context(
                            &safe_query,
                            &history,
                            &new_summary,
                            end,
                            LIGHT_SYSTEM,
                            crate::context::context_budget(),
                        );
                        if let Some(cid) = conversation_id.as_deref() {
                            let _ = conversations::set_summary(
                                &state.db,
                                cid,
                                &new_summary,
                                end as i64,
                            );
                        }
                    }
                }
            }
        }
    }

    let context_stats = serde_json::to_value(&rust_context.stats).unwrap_or_default();

    // Rust owns decomposition parsing, heuristic fallback and dependency waves.
    let mut planned_tasks = Vec::new();
    if rust_is_complex {
        if let Some(decompose_model) = assignments
            .get("decompose")
            .and_then(Value::as_str)
            .and_then(|name| specs.iter().find(|spec| spec.name == name))
        {
            planned_tasks = ai_client::decompose(decompose_model, &safe_query)
                .await
                .unwrap_or_default();
        }
        if planned_tasks.is_empty() {
            planned_tasks = crate::orchestrator::fallback_decompose(&safe_query);
        }
        if planned_tasks.is_empty() {
            planned_tasks.push(crate::orchestrator::SubTask {
                id: 1,
                description: safe_query.clone(),
                task_type: "complex_reasoning".into(),
                depends_on: Vec::new(),
                estimated_output_tokens: 500,
            });
        }
    }
    let dependency_waves = crate::orchestrator::dependency_waves(&planned_tasks);

    let events = match ai_client::orchestrate_native(
        &state.db,
        &safe_query,
        &history,
        &specs,
        conversation_id.as_deref().unwrap_or(""),
        &assignments,
        &rust_context.messages,
        &context_stats,
        rust_is_complex,
        &planned_tasks,
        &dependency_waves,
    )
    .await
    {
        Ok(e) => e,
        Err(e) => return err_response(e),
    };

    // Forward each event as it arrives (true SSE, not buffered). The provider
    // adapters stream `token` deltas; the browser renders them incrementally.
    let conv_for_events = conversation_id.clone();
    // P1.a：编排级别的聚合请求号——有会话 id 用它，否则自生成（供 usage 行串联同一次编排的多次 task_done）
    let orchestrate_rid = conversation_id.clone().unwrap_or_else(|| {
        format!(
            "orchestrate-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        )
    });
    // P1.d：编排主 query 副本，供闭包内按 shadow_ratio 后台采样双跑（不改返回）。
    let shadow_query = safe_query;
    // 流式闭包内需要 DB 句柄（Db 是连接池的轻量 clone）。
    let db = state.db.clone();
    let body = Body::from_stream(events.map(move |ev| {
        // P2-3：事件里的副作用落库（摘要写入 / 缓存校准 / usage / 健康 / 质量信号）
        // 全部挪到 blocking 线程执行，流式转发主循环零 SQLite 等待。
        // 副作用与事件顺序解耦，失败均非致命。
        if ev.event == "summary_updated"
            || ev.event == "task_done"
            || ev.data.get("cache_sim").is_some()
        {
            let persist_db = db.clone();
            let event_name = ev.event.clone();
            let persist_data = ev.data.clone();
            let persist_models = models.clone();
            let persist_conv = conv_for_events.clone();
            let persist_query = shadow_query.clone();
            let persist_rid = orchestrate_rid.clone();
            tokio::spawn(async move {
                // rusqlite 是同步 IO，必须进 blocking 线程池（P2-3）。
                let _ = tokio::task::spawn_blocking(move || {
                    persist_orchestrate_event(
                        persist_db,
                        &event_name,
                        persist_data,
                        persist_models,
                        persist_conv,
                        &persist_query,
                        &persist_rid,
                    );
                })
                .await;
            });
        }
        let data = serde_json::to_string(&ev.data).unwrap_or_default();
        Ok::<_, std::io::Error>(bytes::Bytes::from(format!(
            "event: {}\ndata: {}\n\n",
            ev.event, data
        )))
    }));
    Response::builder()
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream"),
        )
        .body(body)
        .unwrap()
}

/// P2-3：编排 SSE 事件携带的副作用落库（摘要回写 / 缓存校准 / usage 明细 /
/// 健康哨点 / 成效质量信号 / 影子采样）集中在此，经由调用方的
/// `spawn_blocking` 在线程池执行；失败均非致命，不影响流式转发。
fn persist_orchestrate_event(
    db: db::Db,
    event: &str,
    data: Value,
    models: Vec<Model>,
    conversation_id: Option<String>,
    shadow_query: &str,
    orchestrate_rid: &str,
) {
    // Rolling-summary persistence: the AI service recomputed the L2
    // summary because the token budget dropped older turns.
    if event == "summary_updated" {
        if let (Some(cid), Some(text), Some(upto)) = (
            conversation_id.as_deref(),
            data.get("text").and_then(|v| v.as_str()),
            data.get("upto").and_then(|v| v.as_i64()),
        ) {
            let _ = conversations::set_summary(&db, cid, text, upto);
        }
    }
    // Semantic-cache calibration: 已随 L-5 死链清理移除（passive 采集零读者，
    // 标签无入口，optimal_threshold 从未接线；见 docs/AUDIT-2026-10-19.md P2-14/P2-15）。
    // Real usage accounting (PRICING-PLAN PR-1 + ROUTING P1.a): one row
    // per LLM 动作的真实用量，按事件携带的 role（task_type）细分——
    // 轻量=general、子任务=各自 task_type、汇总=aggregate，便于按角色成本归因。
    // 只记带用量的 task_done（每个成功 LLM 调用都会发）；不记失败。
    if event == "task_done" {
        // 读取 role/task_type：1) 事件显式字段；2) 汇总(agg, id=0)；3) 未知
        let role = data
            .get("task_type")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| {
                data.get("id")
                    .and_then(|v| v.as_i64())
                    .filter(|&id| id == 0)
                    .map(|_| "aggregate".to_string())
            })
            .unwrap_or_else(|| "unknown".to_string());
        let model = data
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let in_tok = data
            .get("input_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let out_tok = data
            .get("output_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        // task_done 事件不带 cached/reasoning/field_missing，走 0 默认
        let is_hit = data
            .get("cache_hit")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        // duration 为秒，换算毫秒落库
        let latency_ms = data
            .get("duration")
            .and_then(|v| v.as_f64())
            .map(|d| d * 1000.0);
        let provider = models
            .iter()
            .find(|m| m.name == model)
            .map(|m| m.provider_name())
            .unwrap_or("unknown");
        let usage_detail = pricing::UsageDetail {
            prompt_tokens: in_tok,
            completion_tokens: out_tok,
            cached_tokens: 0,
            reasoning_tokens: 0,
            cache_creation_tokens: 0,
            field_missing: false,
        };
        let (mut act_cost, act_input_cost, zm) = priced_usage(&db, provider, &model, &usage_detail);
        // P2.b 语义缓存命中省下的金额：未真正调用供应商费用为 0，但本应花费的 act_cost 保留，
        // 用作「缓存为您节省 ¥X」的账实来源（cost 仍记 0）。
        let cache_saved_cost = if is_hit { act_cost } else { 0.0 };
        if is_hit {
            act_cost = 0.0;
        }
        // C2：子任务级 est_input_cost 由 plan-subtask 响应经 task_done 事件透传
        let est_input_cost = data
            .get("est_input_cost")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let _ = db.insert_usage(&db::UsageRecord {
            model_name: &model,
            user_id: "default",
            input_tokens: in_tok,
            output_tokens: out_tok,
            cost: act_cost,
            task_type: Some(&role),
            cache_hit: is_hit,
            latency_ms,
            request_id: Some(orchestrate_rid),
            extra: Some(db::UsageExtra {
                cached_tokens: 0,
                reasoning_tokens: 0,
                est_cost: 0.0,
                act_cost,
                zone_multiplier: zm,
                conversation_id: conversation_id.clone(),
                field_missing: false,
                cache_saved_cost,
                api_source: None,
                est_input_cost,
                act_input_cost,
            }),
        });
        // P3：按 task_done 成功/失败喂健康哨点（模型可达性，无 role 归属冲突）
        if model != "unknown" {
            let ok = data
                .get("error")
                .and_then(|v| v.as_str())
                .is_none_or(|s| s.is_empty());
            crate::health::record_outcome(&db, &model, ok);
        }
        // P1.c：按 task_done 是否带 error 下发成功/失败成效信号（skill/model-任务 打点）。
        // 模型解不出时（unknown）无真实归属，跳过打点避免误伤。
        if model != "unknown" && role != "unknown" {
            let kind = if data
                .get("error")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.is_empty())
            {
                QualitySignalKind::SubtaskFail
            } else {
                QualitySignalKind::Success
            };
            db.upsert_model_task_score_signal(&model, &role, kind).ok();
        }
        // P4：子任务升档（P4.c）把被跳过的轻量模型按 P3 相同语义记 Escalation 信号——
        // 其质量信号不达标（零成本判别），让路由学习少用该模型。final model 仍记 Success。
        if let Some(ef) = data.get("escalated_from").and_then(|v| v.as_str()) {
            if !ef.is_empty() && ef != model && role != "unknown" {
                db.upsert_model_task_score_signal(ef, &role, QualitySignalKind::Escalation)
                    .ok();
            }
        }
        // P1.d：按 shadow_ratio 概率后台采样双跑（以主 query 作路由样本），不改返回。
        maybe_shadow_sample(db.clone(), models.clone(), role, shadow_query.to_string());
    }
}

// ── Services (process management) ──

/// A service's status: the port probe is authoritative. The child handle is
/// used to detect *our* spawned process dying while the port stays answered
/// (a stale process holding the port) — reported as "conflict".
async fn services_status(State(state): State<AppState>) -> Json<Value> {
    // Port probes (async HTTP).
    let provider_ready = state
        .db
        .list_models(true)
        .map(|m| !m.is_empty())
        .unwrap_or(false);
    let ollama_responding = crate::processes::check_ollama_health().await;

    // Child handles we manage. `None` means we reused an existing instance
    // (start_* returned Ok(None)); that's healthy, not a conflict.
    let ollama_owns = owns_child(&state, "ollama");

    let service = |name: &str, owns: bool, responding: bool| -> Value {
        match (owns, responding) {
            // We hold a live child OR we reused an existing instance.
            (true, true) | (false, true) => json!({
                "name": name, "status": "Up (healthy)", "healthy": true, "detail": ""
            }),
            (true, false) => json!({
                "name": name,
                "status": "进程存活但无响应",
                "healthy": false,
                "detail": "子进程在运行，但健康检查失败"
            }),
            (false, false) => json!({
                "name": name, "status": "Down", "healthy": false, "detail": ""
            }),
        }
    };

    let mut services = json!([
        {
            "name": "Core Server",
            // Reaching this handler proves the server process is alive and
            // responding; expose uptime so the UI can show real state.
            "status": format!("Up ({}s)", state.started_at.elapsed().as_secs()),
            "healthy": true,
            "detail": "HTTP 自检通过",
        },
        service("Ollama", ollama_owns, ollama_responding),
        {"name":"Native Providers","status":if provider_ready {"Up (configured)"} else {"未配置模型"},"healthy":provider_ready,"detail":"Rust 原生 OpenAI-compatible / Anthropic"},
    ]);
    // Add an install hint to the Ollama entry when it's not installed at all.
    if let Some(ollama) = services
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["name"].as_str() == Some("Ollama"))
    {
        if !crate::processes::ollama_installed() {
            // 安装提示按平台给：Windows/macOS 没有 install.sh 脚本链路。
            let hint = if cfg!(windows) {
                "未安装 Ollama。本地模型不可用（云 API 不受影响）。安装: https://ollama.com/download/windows 下载 OllamaSetup.exe"
            } else if cfg!(target_os = "macos") {
                "未安装 Ollama。本地模型不可用（云 API 不受影响）。安装: brew install ollama（或 https://ollama.com/download/mac 下载 dmg）"
            } else {
                "未安装 Ollama。本地模型不可用（云 API 不受影响）。安装: curl -fsSL https://ollama.com/install.sh | sh"
            };
            ollama["detail"] = json!(hint);
        }
    }
    let healthy = services
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["healthy"].as_bool().unwrap_or(false))
        .count();
    let running = services
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["status"].as_str().unwrap_or("").starts_with("Up"))
        .count();
    Json(json!({
        "services": services,
        "total": services.as_array().unwrap().len(),
        "healthy": healthy,
        "running": running,
    }))
}

/// True if we hold a live child handle for the named service.
fn owns_child(state: &AppState, name: &str) -> bool {
    let mut guard = state.children.lock().unwrap_or_else(|p| p.into_inner());
    let child = match name {
        "ollama" => guard.ollama.as_mut(),
        _ => return false,
    };
    match child {
        Some(c) => c.try_wait().map(|st| st.is_none()).unwrap_or(false),
        None => false,
    }
}

/// Clean up child processes spawned by this LLooM instance (never kills unrelated
/// host processes). Shared by `/api/shutdown` and SIGINT/SIGTERM handlers.
pub fn shutdown_all(state: &AppState) {
    let mut guard = state.children.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(mut child) = guard.ollama.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// `/api/shutdown` kills the whole process — even when the server is bound to a
/// non-loopback address (LAN exposure with API keys), this endpoint stays
/// loopback-only at the handler level, independent of the middleware guard.
fn shutdown_peer_allowed(addr: std::net::SocketAddr) -> bool {
    addr.ip().is_loopback()
}

async fn shutdown_server(
    State(_state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<std::net::SocketAddr>,
) -> Response {
    if !shutdown_peer_allowed(addr) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Notify the server's graceful shutdown future after a brief delay so the
    // JSON response flushes cleanly and in-flight streams can drain.
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        crate::logging::info("core", "shutdown requested via API, initiating graceful drain...");
        shutdown_notify().notify_waiters();
    });
    Json(json!({ "shutting_down": true })).into_response()
}

// ── System ──

fn allowed_folder_path(raw: &str) -> Option<std::path::PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains("://") {
        return None;
    }
    let candidate = match trimmed {
        "data" => crate::config::data_dir(),
        "logs" => crate::config::log_dir(),
        _ => std::path::PathBuf::from(trimmed),
    };
    let canonical = std::fs::canonicalize(&candidate).ok()?;
    if !canonical.is_dir() {
        return None;
    }
    let allowed_roots = [crate::config::data_dir(), crate::config::log_dir()];
    let within_allowed = allowed_roots.iter().any(|root| {
        std::fs::canonicalize(root)
            .map(|r| canonical.starts_with(&r))
            .unwrap_or(false)
    });
    if within_allowed {
        Some(canonical)
    } else {
        None
    }
}

async fn open_folder(Json(body): Json<Value>) -> Json<Value> {
    let path = body.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let ok = match allowed_folder_path(path) {
        Some(dir) => crate::processes::reveal_in_file_manager(&dir.to_string_lossy()),
        None => false,
    };
    Json(json!({ "ok": ok }))
}

async fn open_web(Json(body): Json<Value>) -> Json<Value> {
    let url = body.get("url").and_then(|v| v.as_str()).unwrap_or("");
    let ok = if browser_url_allowed(url) {
        crate::processes::open_browser(url)
    } else {
        false
    };
    Json(json!({ "ok": ok }))
}

fn browser_url_allowed(url: &str) -> bool {
    reqwest::Url::parse(url)
        .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

#[cfg(test)]
mod browser_url_tests {
    use super::browser_url_allowed;

    #[test]
    fn only_http_and_https_are_launchable() {
        assert!(browser_url_allowed("https://example.com/"));
        assert!(!browser_url_allowed("file:///etc/passwd"));
        assert!(!browser_url_allowed("javascript:alert(1)"));
    }
}

// ── Background jobs (PRICING-PLAN §6.2 / §7) ──

/// 挂载后台任务：日级校准 job + 探针循环 + 24h 定价刷新循环。
/// 在 main 启动 axum::serve 前调用。
pub fn spawn_background_jobs(db: db::Db) -> Vec<tokio::task::JoinHandle<()>> {
    vec![
        tokio::spawn(calibration_job(db.clone())),
        tokio::spawn(crate::probe::probe_loop(db.clone())),
        tokio::spawn(pricing_refresh_loop(db.clone())),
        tokio::spawn(health_probe_loop(db.clone())), // P3 主动探测
        tokio::spawn(api_key_request_cleanup(db.clone())),
        tokio::spawn(crate::review::aiq_report_loop(db)), // N2.a 路由体检（6h，首跑立即）
    ]
}

async fn api_key_request_cleanup(db: db::Db) {
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(
        API_KEY_CLEANUP_INTERVAL_SECS,
    ));
    loop {
        ticker.tick().await;
        if let Err(e) = db.prune_api_key_requests() {
            crate::logging::error("core", &format!("清理过期 API Key RPM 记录失败: {e}"));
        }
        if let Err(e) = db.prune_api_key_reservations() {
            crate::logging::error("core", &format!("清理过期额度预留失败: {e}"));
        }
    }
}

/// 日级校准 job：每天聚合昨天用量 → 写 price_calibration → 更新命中率 EWMA →
/// 对账偏差连续越界 3 天则标 price_stale（PRICING-PLAN §6.2）。
async fn calibration_job(db: db::Db) {
    let mut ticker =
        tokio::time::interval(std::time::Duration::from_secs(CALIBRATION_INTERVAL_SECS));
    ticker.tick().await; // 跳过立即触发
    loop {
        ticker.tick().await;
        if let Err(e) = run_daily_calibration(&db).await {
            crate::logging::error("core", &format!("calibration job failed: {e}"));
        }
    }
}

/// EWMA α：0.15 ≈ 10 天半衰，对周级调价够灵敏又不抖。
const HIT_RATE_EWMA_ALPHA: f64 = 0.15;
/// stale 判定阈值与去抖天数。
const DRIFT_UPPER: f64 = 1.2;
const DRIFT_LOWER: f64 = 0.8;
const STALE_STREAK_DAYS: i64 = 3;
/// 校准样本下限（低于此样本数不计算，避免单次调用污染）。
const MIN_CALIBRATION_CALLS: i64 = 50;

async fn run_daily_calibration(db: &db::Db) -> Result<()> {
    let now = now_epoch_secs();
    let (y, m, d, _, _) = pricing::beijing_parts(now - CALIBRATION_INTERVAL_SECS as i64, 8); // 北京昨天
    let day = format!("{y:04}-{m:02}-{d:02}");
    let rows = db.aggregate_usage_by_model_day(&day)?;
    for r in &rows {
        if r.calls < MIN_CALIBRATION_CALLS {
            continue;
        }
        // C2 对账升级：优先输入侧分项（act_input/est_input，精确无 est_out 误差）；
        // est_input 全 0（旧数据/未落分列）回落总额口径 act/est。
        let ratio = if r.est_input_cost > 0.0 {
            r.act_input_cost / r.est_input_cost
        } else if r.est_cost > 0.0 {
            r.act_cost / r.est_cost
        } else {
            1.0
        };
        let hit_rate = if r.input_tokens > 0 {
            r.cached_tokens as f64 / r.input_tokens as f64
        } else {
            0.0
        };
        let out_in = if r.input_tokens > 0 {
            r.output_tokens as f64 / r.input_tokens as f64
        } else {
            0.0
        };
        db.upsert_price_calibration(&db::CalibrationRow {
            provider: r.provider.clone(),
            model: r.model.clone(),
            as_of: day.clone(),
            calls: r.calls,
            est_cost: r.est_cost,
            act_cost: r.act_cost,
            input_side_ratio: ratio,
            cache_hit_rate: hit_rate,
            out_in_ratio: out_in,
            field_missing_count: r.field_missing,
        })?;
        // 命中率 EWMA（喂路由 hit_rates——PR-5 落地后读取；当前先行维护）
        let _ = HIT_RATE_EWMA_ALPHA;
        // stale 去抖：连续 3 天越界才标（单日计费异常不误报）
        if !(DRIFT_LOWER..=DRIFT_UPPER).contains(&ratio) {
            let streak = db.stale_streak(&r.provider, &r.model, STALE_STREAK_DAYS)?;
            if streak >= STALE_STREAK_DAYS {
                db.mark_price_stale(&r.provider, &r.model, true, "calibration_drift")?;
            }
        }
    }
    Ok(())
}

// ── Pricing + probe API (PRICING-PLAN §10) ──

/// GET /api/pricing/specs[?stale=true] —— 列出 PriceSpec。
async fn pricing_specs(
    State(state): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>> {
    let mut specs = state.db.list_price_specs()?;
    if q.get("stale")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false)
    {
        specs.retain(|s| s.price_stale);
    }
    Ok(Json(serde_json::to_value(specs).unwrap_or_default()))
}

/// PUT /api/pricing/specs/{provider}/{model} —— 手工改价（强制转正 manual）。
#[derive(Debug, Deserialize)]
struct PriceSpecUpdate {
    input_cost: f64,
    output_cost: f64,
    #[serde(default)]
    cache_read_cost: Option<f64>,
    #[serde(default)]
    cache_write_cost: Option<f64>,
    #[serde(default)]
    reasoning_cost: Option<f64>,
    #[serde(default)]
    tiered_json: Option<String>,
    #[serde(default)]
    zone_ref: Option<String>,
    #[serde(default)]
    cny_list_price_json: Option<String>,
}

async fn pricing_spec_update(
    State(state): State<AppState>,
    Path((provider, model)): Path<(String, String)>,
    Json(body): Json<PriceSpecUpdate>,
) -> Result<Json<Value>> {
    // 录入断言：量纲强制 USD/token
    for v in [body.input_cost, body.output_cost] {
        if !(MIN_PRICE_PER_TOKEN..=MAX_PRICE_PER_TOKEN).contains(&v) {
            return Err(AppError::InvalidRequest(format!(
                "price {v} out of USD/token range [{MIN_PRICE_PER_TOKEN}, {MAX_PRICE_PER_TOKEN}]; expected per-token value"
            )));
        }
    }
    state.db.upsert_price_spec(&db::PriceSpecInput {
        provider: &provider,
        model: &model,
        input_cost: body.input_cost,
        output_cost: body.output_cost,
        cache_read_cost: body.cache_read_cost,
        cache_write_cost: body.cache_write_cost,
        reasoning_cost: body.reasoning_cost,
        tiered_json: body.tiered_json.as_deref(),
        zone_ref: body.zone_ref.as_deref(),
        cny_list_price_json: body.cny_list_price_json.as_deref(),
    })?;
    Ok(Json(
        json!({ "ok": true, "provider": provider, "model": model }),
    ))
}

/// GET /api/pricing/calibration?days=30 —— 校准曲线。
async fn pricing_calibration(
    State(state): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>> {
    let days: i64 = q
        .get("days")
        .and_then(|v| v.parse().ok())
        .unwrap_or(30)
        .clamp(1, 365);
    let rows = state.db.list_price_calibration(days)?;
    Ok(Json(serde_json::to_value(rows).unwrap_or_default()))
}

// ── P2.a 定价刷新（P2.a job + POST /api/pricing/refresh + accept） ──

/// P2.a 刷新编排：拉 litellm 远端价格 → 解析 → 应用到本地「非 manual」行。
/// 主源 jsdelivr，回退 ghproxy 镜像（本机网络受限）；全部不可达返回 Err（调用方静默，保留本地值）。
/// 返回 (更新行数, 远端条数, 被保留的 manual 行数)。
async fn run_pricing_refresh(db: &db::Db) -> std::result::Result<(usize, usize, usize), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(HTTP_REQUEST_TIMEOUT_SECS))
        .build()
        .map_err(|e| e.to_string())?;
    let urls = [
        "https://cdn.jsdelivr.net/gh/BerriAI/litellm@main/model_prices_and_context_window.json",
        "https://mirror.ghproxy.com/https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json",
    ];
    let mut raw: Option<String> = None;
    for u in urls {
        match client.get(u).send().await {
            Ok(r) if r.status().is_success() => {
                if let Ok(t) = r.text().await {
                    raw = Some(t);
                    break;
                }
            }
            _ => continue,
        }
    }
    let Some(raw) = raw else {
        return Err("pricing refresh: all mirrors unreachable".into());
    };
    let remote = pricing::parse_remote_prices(&raw);
    let remote_total = remote.len();
    let specs = db.list_price_specs().map_err(|e| e.to_string())?;
    let mut updated = 0usize;
    let mut manual = 0usize;
    for s in &specs {
        if s.price_source == "manual" {
            manual += 1;
            continue;
        }
        if let Some(rp) = remote.get(&(s.provider.clone(), s.model.clone())) {
            let hit = db
                .refresh_price_spec(
                    &s.provider,
                    &s.model,
                    rp.input_cost,
                    rp.output_cost,
                    rp.cache_read_cost,
                )
                .unwrap_or(false);
            if hit {
                updated += 1;
            }
        }
    }
    Ok((updated, remote_total, manual))
}

/// POST /api/pricing/refresh —— 手动触发刷新（不覆盖 manual；断网/镜像不可达返回错误但不动本地值）。
async fn pricing_refresh(State(state): State<AppState>) -> Result<Json<Value>> {
    match run_pricing_refresh(&state.db).await {
        Ok((updated, remote_total, manual)) => {
            // 顺带刷新第三方参考价（best-effort，失败不影响主刷新结果）
            let reference = match run_reference_refresh(&state.db).await {
                Ok(n) => json!({ "ok": true, "matched": n }),
                Err(e) => json!({ "ok": false, "error": e }),
            };
            Ok(Json(json!({
                "ok": true, "updated": updated, "remote_total": remote_total, "manual_kept": manual,
                "reference": reference,
            })))
        }
        Err(e) => Err(AppError::Internal(e)),
    }
}

// ── PR-x 第三方参考价层（OpenRouter；只对账不覆盖 price_specs） ──

/// 参考价刷新：拉 OpenRouter /api/v1/models → 匹配全部本地 spec（含 manual——
/// 参考层正是为了发现 manual 锚定价与市场脱节）→ upsert price_reference。
/// 返回匹配条数；网络失败返回 Err（调用方静默）。
async fn run_reference_refresh(db: &db::Db) -> std::result::Result<usize, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(HTTP_PROVIDER_TIMEOUT_SECS))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get("https://openrouter.ai/api/v1/models")
        .send()
        .await
        .map_err(|e| format!("openrouter unreachable: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("openrouter http {}", resp.status()));
    }
    let raw = resp.text().await.map_err(|e| e.to_string())?;
    let catalog = pricing::parse_openrouter_prices(&raw);
    if catalog.is_empty() {
        return Err("openrouter: parsed 0 entries".into());
    }
    let specs = db.list_price_specs().map_err(|e| e.to_string())?;
    let mut matched = 0usize;
    for s in &specs {
        if let Some(p) = pricing::match_openrouter(&s.model, &catalog) {
            if db
                .upsert_price_reference(
                    &s.provider,
                    &s.model,
                    "openrouter",
                    &p.id,
                    p.input_cost,
                    p.output_cost,
                )
                .is_ok()
            {
                matched += 1;
            }
        }
    }
    Ok(matched)
}

/// GET /api/pricing/reference —— 参考价 × 本地图价联表（含偏差 %），定价页消费。
async fn pricing_reference(State(state): State<AppState>) -> Result<Json<Value>> {
    let rows = state.db.list_price_references()?;
    Ok(Json(serde_json::to_value(rows).unwrap_or_default()))
}

/// POST /api/pricing/reference/refresh —— 手动刷新参考价。
async fn pricing_reference_refresh(State(state): State<AppState>) -> Result<Json<Value>> {
    match run_reference_refresh(&state.db).await {
        Ok(matched) => Ok(Json(json!({ "ok": true, "matched": matched }))),
        Err(e) => Err(AppError::Internal(e)),
    }
}

/// POST /api/pricing/specs/{provider}/{model}/accept —— 采纳刷新价为 manual（此后不被刷新覆盖）。
async fn pricing_accept(
    State(state): State<AppState>,
    Path((provider, model)): Path<(String, String)>,
) -> Result<Json<Value>> {
    if !state.db.accept_price_spec(&provider, &model)? {
        return Err(AppError::NotFound(format!(
            "price spec {provider}/{model} not found"
        )));
    }
    Ok(Json(
        json!({ "ok": true, "provider": provider, "model": model }),
    ))
}

/// P2.a 后台 24h 刷新 job：周期拉远端价；断网失败静默（保留本地值，不影响主流程）。
async fn pricing_refresh_loop(db: db::Db) {
    let mut int = tokio::time::interval(std::time::Duration::from_secs(SECONDS_PER_DAY));
    int.tick().await; // 首个周期：启动后 24h 才首次触发
    loop {
        int.tick().await;
        let _ = run_pricing_refresh(&db).await;
        let _ = run_reference_refresh(&db).await; // 参考层同步刷新，失败静默
    }
}

/// GET /api/probe/stats —— 探针月消耗/预算/命中验证。
async fn probe_stats(State(state): State<AppState>) -> Result<Json<Value>> {
    let s = state.db.probe_stats()?;
    Ok(Json(json!({
        "monthly_limit_usd": crate::probe::budget().monthly_limit_usd(),
        "monthly_limit_cny": crate::probe::budget().monthly_limit_usd() * 7.2,
        "spend_usd": s.spend_usd,
        "rounds": s.rounds,
        "hit_verifications": s.hit_verifications,
        "hit_failures": s.hit_failures,
        "failures": s.failures,
    })))
}

/// PUT /api/probe/budget —— 调整探针月预算（CNY 或 USD，二选一）。
#[derive(Debug, Deserialize)]
struct ProbeBudgetBody {
    #[serde(default)]
    monthly_limit_cny: Option<f64>,
    #[serde(default)]
    monthly_limit_usd: Option<f64>,
}

async fn probe_budget_update(Json(body): Json<ProbeBudgetBody>) -> Json<Value> {
    let usd = body
        .monthly_limit_usd
        .or_else(|| body.monthly_limit_cny.map(|c| c / 7.2))
        .unwrap_or(0.0);
    crate::probe::budget().set_monthly_limit_usd(usd);
    Json(json!({ "ok": true, "monthly_limit_usd": crate::probe::budget().monthly_limit_usd() }))
}

/// P3：routing overhead 报告——快速路径 time-to-decision 的预算与实现健康度。
/// 快路径 >10ms / 全路径 >100ms 视为实现 bug（此处标注 slow 供告警/CI 断言）。
#[derive(Deserialize)]
struct OverheadQuery {
    days: Option<i64>,
}

/// P4.a：子任务级 plan-subtask 回调（编排器每子任务按其 task_type 独立 plan）。
/// 无状态：入 task_type/预估 token/预算档 → 出 primary + fallback 链 + escalation_enabled。
/// 返回模型名，由本进程 models 池解析成 ModelSpec。
#[derive(Deserialize)]
struct PlanSubtaskRequest {
    task_type: String,
    est_in_tokens: Option<i64>,
    est_out_tokens: Option<i64>,
    budget_tier: Option<String>,
    /// PR-8：deferrable=1 时按谷价估成本（B 端批/夜间评测接入预留；默认 false 实时）。
    #[serde(default)]
    deferrable: bool,
}
async fn rust_plan_subtask(
    State(state): State<AppState>,
    Json(req): Json<PlanSubtaskRequest>,
) -> Result<Json<Value>> {
    let est_in = req
        .est_in_tokens
        .unwrap_or(DEFAULT_ESTIMATED_INPUT_TOKENS)
        .max(0);
    // P5.c：est_out 未显式传时用该角色真实均值（avg_out_tokens）；预算档未传时从全局水位注出。
    let est_out = match req.est_out_tokens {
        Some(v) => v.max(0),
        None => state.db.task_avg_out_tokens(&req.task_type).round() as i64,
    };
    let tier = match req.budget_tier {
        Some(t) => t,
        None => state
            .db
            .global_budget_ratio()
            .map(router::budget_tier_from_ratio)
            .unwrap_or("normal")
            .to_string(),
    };
    let models = state.db.list_models(true)?;

    let outcome = match router::plan_for_task(
        &state.db,
        &req.task_type,
        &models,
        est_in,
        est_out,
        &tier,
        req.deferrable,
    ) {
        Ok(o) => o,
        Err(e) => {
            return Ok(Json(json!({
                "primary": null,
                "fallback_chain": [],
                "escalation_enabled": false,
                "tier_req": 0,
                "error": e.to_string(),
            })));
        }
    };
    let escalation_enabled = state
        .db
        .get_routing_policy(&req.task_type)
        .ok()
        .flatten()
        .map(|p| p.escalation_enabled == 1)
        .unwrap_or(false);
    // PR-8：deferrable 时回传「预计谷时执行时刻」（epoch 秒；0 = 无需延迟/实时）。
    let defer_until = if req.deferrable {
        router::next_valley_epoch(zone_resolver(&state.db), now_epoch_secs()).unwrap_or(0)
    } else {
        0
    };
    Ok(Json(json!({
        "primary": outcome.primary,
        "fallback_chain": outcome.fallback_chain,
        "escalation_enabled": escalation_enabled,
        "tier_req": 0,
        "defer_until": defer_until,
        // C2：输入侧事前估算，task_done 事件原样透传回编排落库
        "est_input_cost": outcome.est_input_cost,
    })))
}

async fn routing_overhead(
    State(state): State<AppState>,
    Query(q): Query<OverheadQuery>,
) -> Result<Json<Value>> {
    let days = q.days.unwrap_or(0);
    if !(0..=90).contains(&days) {
        return Err(AppError::InvalidRequest("days 需在 [0,90]".into()));
    }
    let (count, avg, p95, max, slow) = state.db.routing_overhead_report(days)?;
    // 纯规则型快路径（method != LLM search）应 < 10ms；含 LLM 分类的全路径 < 100ms。
    let fast_path_healthy = avg < 10.0; // 全量均值近似快路径，详细按 method 留后续拆
    Ok(Json(json!({
        "days": days,
        "count": count,
        "avg_ms": avg,
        "p95_ms": p95,
        "max_ms": max,
        "slow_count": slow,
        "fast_path_healthy": fast_path_healthy,
        "note": "快路径>10ms / 全路径>100ms 视为实现 bug",
    })))
}

/// N3.b：Prometheus 指标导出（文本 0.0.4 格式，零新依赖，见 metrics.rs）。
async fn metrics_export(State(state): State<AppState>) -> impl axum::response::IntoResponse {
    match crate::metrics::render(&state.db) {
        Ok(body) => (
            [(
                axum::http::header::CONTENT_TYPE,
                "text/plain; version=0.0.4; charset=utf-8",
            )],
            body,
        ),
        Err(e) => (
            [(
                axum::http::header::CONTENT_TYPE,
                "text/plain; version=0.0.4; charset=utf-8",
            )],
            format!("# metrics render error: {e}\n"),
        ),
    }
}

/// P3：主动探测——对 `down`/`degraded` 模型每 `health.probe_sec` 发最小请求试探恢复。
/// 探针成功 → `down`→`up`（状态机驱动），失败保持，不阻塞主流程。
async fn health_probe_loop(db: db::Db) {
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(
        config::health_probe_sec(&db),
    ));
    ticker.tick().await; // 启动后首个周期才执行
    loop {
        ticker.tick().await;
        // 重新读间隔（运行时调整生效）
        let secs = config::health_probe_sec(&db);
        if secs != ticker.period().as_secs() {
            ticker = tokio::time::interval(std::time::Duration::from_secs(secs));
            ticker.tick().await;
        }
        probe_down_models(&db).await;
    }
}

async fn probe_down_models(db: &db::Db) {
    let models = match db.list_models(true) {
        Ok(m) => m,
        Err(e) => {
            crate::logging::error("health", &format!("list_models failed: {e}"));
            return;
        }
    };
    for m in models
        .iter()
        .filter(|m| m.health_state == "down" || m.health_state == "degraded")
        .filter(|m| {
            !matches!(m.backend, crate::models::Backend::Cloud { .. })
                || !config::api_key_for(m.api_key_env()).is_empty()
        })
    {
        if crate::health::current_state(&m.name) == "unknown" {
            crate::health::seed_state(db, &m.name, &m.health_state);
        }
        // 最小试探：1 token、低温度、仅确认可达（不产生有意义的答复），单次探测限时 15s。
        let spec = ai_client::ModelSpec::from(m);
        let probe_msg = serde_json::json!({
            "role": "user",
            "content": "ping"
        });
        let ok = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            ai_client::chat(&spec, &[probe_msg], 1, 0.0, None),
        )
        .await
        .map(|r| r.is_ok())
        .unwrap_or(false);
        let state = crate::health::record_outcome(db, &m.name, ok);
        if ok {
            crate::logging::info("health", &format!("probe recovered {} → {state}", m.name));
        }
    }
}

// ── Router ──

fn remote_api_allowed(path: &str, local: bool, has_api_keys: bool) -> bool {
    local
        || path == "/api/health"
        || !(path.starts_with("/api/")
            || path == "/metrics"
            || (path.starts_with("/v1/") && !has_api_keys))
}

fn local_origin_allowed(headers: &axum::http::HeaderMap) -> bool {
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.parse::<axum::http::uri::Authority>().ok())
    else {
        return false;
    };
    if !matches!(
        host.host().to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "[::1]"
    ) {
        return false;
    }
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true; // CLI and other non-browser clients do not send Origin.
    };
    let Some(uri) = origin
        .to_str()
        .ok()
        .and_then(|s| s.parse::<axum::http::Uri>().ok())
    else {
        return false;
    };
    matches!(uri.scheme_str(), Some("http" | "https"))
        && uri.authority().is_some_and(|authority| authority == &host)
        && uri.path() == "/"
        && uri.query().is_none()
}

/// The browser management API is local-only. Remote OpenAI-compatible clients
/// may use /v1 only after an API key has been configured locally.
async fn remote_api_guard(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: middleware::Next,
) -> Response {
    let path = request.uri().path();
    let local = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|ConnectInfo(addr)| addr.ip().is_loopback());
    let has_api_keys = if !local && path.starts_with("/v1/") {
        state.db.list_api_keys().is_ok_and(|keys| !keys.is_empty())
    } else {
        false
    };
    if !remote_api_allowed(path, local, has_api_keys) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if local
        && (path.starts_with("/api/") || path.starts_with("/v1/") || path == "/metrics")
        && !local_origin_allowed(request.headers())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

#[cfg(test)]
mod remote_api_tests {
    use super::remote_api_allowed;
    use super::validated_since;

    #[test]
    fn management_is_local_only_and_remote_proxy_requires_keys() {
        assert!(remote_api_allowed("/api/shutdown", true, false));
        assert!(!remote_api_allowed("/api/shutdown", false, true));
        assert!(!remote_api_allowed("/api/api-keys", false, true));
        assert!(!remote_api_allowed("/metrics", false, true));
        assert!(!remote_api_allowed("/v1/models", false, false));
        assert!(remote_api_allowed("/v1/models", false, true));
        assert!(remote_api_allowed("/api/health", false, false));
    }

    #[test]
    fn usage_since_is_normalized_not_passed_through() {
        assert_eq!(validated_since(None).unwrap(), None);
        assert_eq!(validated_since(Some("")).unwrap(), None);
        assert_eq!(validated_since(Some("  ")).unwrap(), None);
        assert_eq!(
            validated_since(Some("2026-10-19")).unwrap(),
            Some("2026-10-19".to_string())
        );
        assert_eq!(
            validated_since(Some("2026-10-19T08:00:00Z")).unwrap(),
            Some("2026-10-19T08:00:00Z".to_string())
        );
        // Unix 秒归一化为当前格式的 UTC ISO 串（CURRENT_TIMESTAMP 语义）
        assert_eq!(
            validated_since(Some("0")).unwrap(),
            Some("1970-01-01 00:00:00".to_string())
        );
        // 无效输入被拒绝而不是被透传
        for bad in [
            "DROP TABLE usage_records",
            "9999-99-99x",
            "2026/10/19",
            "abc",
            &"x".repeat(64),
        ] {
            assert!(validated_since(Some(bad)).is_err(), "应拒绝: {bad}");
        }
    }
}

#[cfg(test)]
mod api_contract_tests {
    use super::{build_router, AppState, Children};
    use crate::db::{BudgetInput, Db};
    use axum::{
        body::{to_bytes, Body},
        extract::ConnectInfo,
        http::{Request, StatusCode},
    };
    use serde_json::json;
    use std::{
        net::SocketAddr,
        sync::{Arc, Mutex},
        time::Instant,
    };
    use tower::ServiceExt;

    fn request(path: &str, peer: &str) -> Request<Body> {
        let mut request = Request::builder()
            .uri(path)
            .header(axum::http::header::HOST, "127.0.0.1:7861")
            .body(Body::empty())
            .unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
        request
    }

    #[tokio::test]
    async fn actual_http_router_enforces_local_admin_and_budget_amount() {
        let path = std::env::temp_dir().join(format!(
            "lloom_api_contract_{}_{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = Db::new(&path).unwrap();
        db.insert_model(&crate::models::Model::fixture("checked-model", "dashscope"))
            .unwrap();
        db.set_model_health("checked-model", "up").unwrap();
        db.upsert_budget(&BudgetInput {
            scope: "user",
            scope_id: "contract",
            max_budget: 1.0,
            duration: "30d",
            scope_task_type: None,
            soft_limit_ratio: None,
            action_on_exceed: None,
        })
        .unwrap();
        let router = build_router(AppState {
            children: Arc::new(Mutex::new(Children::default())),
            started_at: Instant::now(),
            db: db.clone(),
        });
        let remote = "192.0.2.1:9000";
        let local = "127.0.0.1:9000";

        assert_eq!(
            router
                .clone()
                .oneshot(request("/api/models", remote))
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        let mut rebinding = request("/api/models", local);
        rebinding.headers_mut().insert(
            axum::http::header::HOST,
            "attacker.example:7861".parse().unwrap(),
        );
        assert_eq!(
            router.clone().oneshot(rebinding).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let mut csrf = request("/api/models", local);
        csrf.headers_mut().insert(
            axum::http::header::ORIGIN,
            "https://attacker.example".parse().unwrap(),
        );
        assert_eq!(
            router.clone().oneshot(csrf).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let mut same_origin = request("/api/models", local);
        same_origin.headers_mut().insert(
            axum::http::header::ORIGIN,
            "http://127.0.0.1:7861".parse().unwrap(),
        );
        assert_eq!(
            router.clone().oneshot(same_origin).await.unwrap().status(),
            StatusCode::OK
        );
        assert_eq!(
            router
                .clone()
                .oneshot(request("/v1/models", remote))
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            router
                .clone()
                .oneshot(request("/api/health", remote))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let path_with_cost =
            "/api/budgets/check?scope=user&scope_id=contract&prospective_cost=1.25";
        assert_eq!(
            router
                .clone()
                .oneshot(request(path_with_cost, remote))
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        let response = router
            .clone()
            .oneshot(request(path_with_cost, local))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["within_budget"], false);
        let response = router
            .clone()
            .oneshot(request(
                "/api/budgets/check?scope=user&scope_id=contract&prospective_cost=0.75",
                local,
            ))
            .await
            .unwrap();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["within_budget"], true);
        // P2-9 浮点边界：0.1+0.2 的 fp 尾差不能把恰好用满 max_budget 判成超支
        db.upsert_budget(&BudgetInput {
            scope: "user",
            scope_id: "fp",
            max_budget: 0.3,
            duration: "30d",
            scope_task_type: None,
            soft_limit_ratio: None,
            action_on_exceed: None,
        })
        .unwrap();
        for cost in [0.1f64, 0.2] {
            db.insert_usage(&crate::db::UsageRecord {
                model_name: "checked-model",
                user_id: "fp",
                input_tokens: 1,
                output_tokens: 1,
                cost,
                task_type: None,
                cache_hit: false,
                latency_ms: None,
                request_id: None,
                extra: None,
            })
            .unwrap();
        }
        assert_eq!(0.1_f64 + 0.2, 0.30000000000000004, "前提：fp 尾差确实存在");
        let response = router
            .clone()
            .oneshot(request(
                "/api/budgets/check?scope=user&scope_id=fp&prospective_cost=0.0",
                local,
            ))
            .await
            .unwrap();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["within_budget"], true, "fp 尾差不应触发超预算判定");
        let response = router
            .clone()
            .oneshot(request("/api/models", local))
            .await
            .unwrap();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["models"][0]["name"], "checked-model");
        assert!(body["models"][0]["health_checked_at"].is_string());
        let mut remote_settings = request("/api/settings/runtime", remote);
        *remote_settings.method_mut() = axum::http::Method::PUT;
        assert_eq!(
            router
                .clone()
                .oneshot(remote_settings)
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        let update = |probe_sec: u64, ratio: f64| {
            let mut request = request("/api/settings/runtime", local);
            *request.method_mut() = axum::http::Method::PUT;
            request.headers_mut().insert(
                axum::http::header::CONTENT_TYPE,
                "application/json".parse().unwrap(),
            );
            *request.body_mut() =
                Body::from(json!({"health_probe_sec":probe_sec,"shadow_ratio":ratio}).to_string());
            request
        };
        assert_eq!(
            router
                .clone()
                .oneshot(update(4, 0.5))
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
        let response = router.clone().oneshot(update(120, 0.25)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["health_probe_sec"], 120);
        assert_eq!(body["shadow_ratio"], 0.25);
        let mut remote_probe = request("/api/models/missing/probe", remote);
        *remote_probe.method_mut() = axum::http::Method::POST;
        assert_eq!(
            router.clone().oneshot(remote_probe).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let mut local_probe = request("/api/models/missing/probe", local);
        *local_probe.method_mut() = axum::http::Method::POST;
        assert_eq!(
            router.clone().oneshot(local_probe).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        drop(router);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn shutdown_requires_loopback_peer_and_bind_requires_api_keys() {
        use super::{non_loopback_bind_permitted, shutdown_peer_allowed};
        assert!(shutdown_peer_allowed("127.0.0.1:9000".parse().unwrap()));
        assert!(shutdown_peer_allowed("[::1]:9000".parse().unwrap()));
        assert!(!shutdown_peer_allowed("192.0.2.1:9000".parse().unwrap()));
        assert!(non_loopback_bind_permitted(true, false));
        assert!(!non_loopback_bind_permitted(false, false));
        assert!(non_loopback_bind_permitted(false, true));
    }

    #[tokio::test]
    async fn shutdown_endpoint_is_rejected_for_remote_peers() {
        let path = std::env::temp_dir().join(format!(
            "lloom_shutdown_guard_{}_{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let router = build_router(AppState {
            children: Arc::new(Mutex::new(Children::default())),
            started_at: Instant::now(),
            db: Db::new(&path).unwrap(),
        });
        let post = |peer: &str| {
            let mut request = request("/api/shutdown", peer);
            *request.method_mut() = axum::http::Method::POST;
            request
        };
        assert_eq!(
            router
                .clone()
                .oneshot(post("192.0.2.1:9000"))
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        drop(router);
        std::fs::remove_file(path).unwrap();
    }
}

pub fn build_router(state: AppState) -> Router {
    // Serve the frontend: static assets from the ui dir, SPA fallback to index.html.
    let ui = config::ui_dir().unwrap_or_default();
    let serve_ui = tower_http::services::ServeDir::new(&ui)
        .not_found_service(tower_http::services::ServeFile::new(ui.join("index.html")));

    Router::new()
        // UI (SPA: static files + fallback to index.html) + health
        .fallback_service(serve_ui)
        .route("/api/health", get(health))
        .route(
            "/api/settings/runtime",
            get(runtime_settings).put(update_runtime_settings),
        )
        // Models
        .route("/api/models", get(list_models).post(register_model))
        .route(
            "/api/models/{name}",
            get(get_model).put(update_model).delete(delete_model),
        )
        .route("/api/models/{name}/probe", post(probe_model))
        // Usage + budgets
        .route("/api/usage", get(get_usage))
        .route("/api/usage/reconcile", get(reconcile_report))
        .route(
            "/api/budgets",
            get(list_budgets).post(set_budget).delete(delete_budget),
        )
        .route("/api/budgets/check", get(check_budget))
        // Pricing + probes (PRICING-PLAN §10)
        .route("/api/pricing/specs", get(pricing_specs))
        .route(
            "/api/pricing/specs/{provider}/{model}",
            put(pricing_spec_update),
        )
        .route(
            "/api/pricing/specs/{provider}/{model}/accept",
            post(pricing_accept),
        )
        .route("/api/pricing/refresh", post(pricing_refresh))
        .route("/api/pricing/reference", get(pricing_reference))
        .route(
            "/api/pricing/reference/refresh",
            post(pricing_reference_refresh),
        )
        .route("/api/pricing/calibration", get(pricing_calibration))
        .route("/api/probe/stats", get(probe_stats))
        .route("/api/probe/budget", put(probe_budget_update))
        // OpenAI 兼容代理接入配置（N1 向导）
        .route("/api/proxy/config", get(crate::openai_compat::proxy_config))
        .route(
            "/api/api-keys",
            get(crate::openai_compat::api_keys_list).post(crate::openai_compat::api_key_create),
        )
        .route(
            "/api/api-keys/{id}",
            put(crate::openai_compat::api_key_update).delete(crate::openai_compat::api_key_delete),
        )
        .route(
            "/api/proxy/selftest",
            post(crate::openai_compat::proxy_selftest),
        )
        // Stats
        .route("/api/stats", get(get_stats))
        // Conversations
        .route(
            "/api/conversations",
            get(list_conversations).post(save_conversation),
        )
        .route(
            "/api/conversations/{id}",
            get(get_conversation)
                .put(rename_conversation)
                .delete(delete_conversation),
        )
        // Two-phase persistence: append (phase 1) / fill-in (phase 2)
        .route(
            "/api/conversations/{id}/messages",
            post(append_conversation_message),
        )
        .route(
            "/api/conversations/{id}/messages/{seq}",
            patch(update_conversation_message),
        )
        // Chat + orchestrate (SSE)
        .route("/api/chat/stream", post(chat_stream))
        .route("/api/orchestrate/stream", post(orchestrate_stream))
        // N1：OpenAI 兼容代理（NEXT-PLAN §二）
        .route(
            "/v1/chat/completions",
            post(crate::openai_compat::chat_completions),
        )
        .route("/v1/models", get(crate::openai_compat::models_list))
        // P1.d 影子评测 + AIQ 重放数据源
        .route(
            "/api/routing/shadow",
            post(routing_shadow).get(routing_shadow_status),
        )
        .route("/api/routing/plan-subtask", post(rust_plan_subtask)) // P4.a 编排器每子任务回调
        .route("/api/routing/overhead", get(routing_overhead))
        // N3.b：Prometheus 指标导出（环回默认，不鉴权——与 /api/health 同级）
        .route("/metrics", get(metrics_export))
        // N2 闭环评估：报告读取 / 手动刷新 / 建议采纳（不自动生效）
        .route("/api/routing/review", get(routing_review))
        .route("/api/routing/review/refresh", post(routing_review_refresh))
        .route("/api/routing/review/adopt", post(routing_review_adopt))
        // Services (process management)
        .route("/api/services/status", get(services_status))
        // System
        .route("/api/system/open-folder", post(open_folder))
        .route("/api/system/open-web", post(open_web))
        .route("/api/shutdown", post(shutdown_server))
        // Semantic cache management
        .layer(middleware::from_fn_with_state(
            state.clone(),
            remote_api_guard,
        ))
        .with_state(state)
}

// ── P1.d 影子评测（shadow evaluation）──

#[derive(Deserialize)]
struct ShadowBody {
    query: String,
    task_type: Option<String>,
}

/// P1.d FNV-1a（32 位）查询指纹，用作 routing_calibration.query_hash 去重的稳定键。
fn shadow_hash(q: &str) -> String {
    let mut h: u32 = 0x811c9dc5;
    for b in q.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    format!("{:08x}", h)
}

/// P1.d 双跑结果。
struct ShadowSample {
    task_type: String,
    routed_model: String,
    baseline_model: String,
    routed_cost: f64,
    baseline_cost: f64,
}

/// P1.d 双跑核心（手动端点与请求热路径后台采样共用）：
/// 现网 `plan()` 路由选择 × 旗舰基线各跑一次，成本走 `priced_usage` 定价真源，
/// 落 `routing_calibration`（source 区分 shadow 采样/手动端点）。
async fn run_shadow_pair(
    db: &db::Db,
    models: Vec<Model>,
    task_type: &str,
    query: &str,
    source: &str,
    dedup: bool,
) -> std::result::Result<ShadowSample, String> {
    if models.is_empty() {
        return Err("无可用模型".to_string());
    }

    // 1) 现网路由：走真实 plan() 看「系统会选谁」；direct/未注册退回注册表首选。
    let classifier = pick_classifier(&models);
    let routing = router::route(db, "auto", query, classifier.as_ref(), None, None, "").await;
    let routed_model = if models.iter().any(|m| m.name == routing.model) {
        routing.model.clone()
    } else {
        models[0].name.clone()
    };

    // 2) 基线：settings 钦定（须已注册），否则取能力档最高者（旗舰）。
    let explicit = db
        .get_setting("routing.shadow_baseline")
        .ok()
        .flatten()
        .filter(|n| models.iter().any(|m| m.name == *n));
    let baseline_model = explicit.unwrap_or_else(|| {
        models
            .iter()
            .filter(|m| m.is_active != 0)
            .max_by_key(|m| m.capability_tier)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| models[0].name.clone())
    });

    // 3) 双跑（并行），成本统一走定价真源。
    let routed_spec: Option<ModelSpec> = models
        .iter()
        .find(|m| m.name == routed_model)
        .map(ModelSpec::from);
    let baseline_spec: Option<ModelSpec> = models
        .iter()
        .find(|m| m.name == baseline_model)
        .map(ModelSpec::from);
    let (routed_cost, baseline_cost) = match (routed_spec, baseline_spec) {
        (Some(r), Some(b)) => {
            let msgs = vec![serde_json::json!({ "role": "user", "content": query })];
            let (rr, br) = tokio::join!(
                ai_client::chat(&r, &msgs, 500, 0.3, None),
                ai_client::chat(&b, &msgs, 500, 0.3, None),
            );
            // 修复：priced_usage 第一参是 provider（此前误传模型名 → spec 永远查不到 →
            // 影子成本恒 0，三线对比/AIQ/权重建议全部失效）
            let cost_of = |res: &std::result::Result<ai_client::ChatResult, AppError>,
                           spec_model: &str|
             -> f64 {
                match res {
                    Ok(x) => {
                        let provider = models
                            .iter()
                            .find(|m| m.name == spec_model)
                            .map(|m| m.provider_name().to_string())
                            .unwrap_or_default();
                        let (c, _, _) = priced_usage(db, &provider, &x.model, &x.usage);
                        if c == 0.0
                            && x.usage.prompt_tokens + x.usage.completion_tokens > 0
                            && !spec_model.is_empty()
                        {
                            // 护栏（历史 bug）：收费模型 tokens>0 却计价 0 → spec 查找失败，样本不可信
                            crate::logging::warn(
                                    "shadow",
                                    &format!(
                                        "{spec_model} tokens>0 但计价为 0（PriceSpec 缺失或 provider 不匹配）"
                                    ),
                                );
                        }
                        c
                    }
                    Err(_) => 0.0,
                }
            };
            (cost_of(&rr, &routed_model), cost_of(&br, &baseline_model))
        }
        _ => return Err("路由/基线模型解析失败".to_string()),
    };

    let t = if task_type.is_empty() {
        routing.task_type.clone()
    } else {
        task_type.to_string()
    };
    // 查询指纹值对真实 query，而非 task_type——否则同任务所有样本同哈希，"防重"失效。
    // 自动采样 dedup=true（避免相同 query 重复膨胀样本数）；手动端点 dedup=false（白名单式审计可重测）。
    let qhash = shadow_hash(query);
    if dedup && db.routing_calibration_exists(&t, &qhash).unwrap_or(false) {
        return Err("该 query 已有影子样本（去重，避免重复膨胀样本数）".to_string());
    }
    let _ = db.insert_routing_calibration(&db::RoutingCalibrationInput {
        task_type: &t,
        query_hash: &qhash,
        routed_model: &routed_model,
        baseline_model: &baseline_model,
        routed_cost,
        baseline_cost,
        source,
    });

    Ok(ShadowSample {
        task_type: t,
        routed_model,
        baseline_model,
        routed_cost,
        baseline_cost,
    })
}

/// P1.d 请求热路径自动采样：按 `routing.shadow_ratio`（默认 0.10，0 即零成本关）
/// 以概率后台 spawn 双跑落库，供 AIQ 离线重放积累样本。
/// 不阻塞主响应、不改返回；后台偶发失败静默（AIQ 只需成功样本）。
fn maybe_shadow_sample(db: db::Db, models: Vec<Model>, task_type: String, query: String) {
    let ratio = config::shadow_ratio(&db);
    if ratio <= 0.0 {
        return;
    }
    // 简易概率采样：SystemTime 纳秒末位 < ratio 即命中（不引 rand 依赖）。
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as f64)
        .unwrap_or(0.0);
    if nanos / 1_000_000_000.0 >= ratio {
        return;
    }
    static SHADOW_SEM: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    let sem = Arc::clone(SHADOW_SEM.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(4))));
    let Ok(permit) = sem.try_acquire_owned() else {
        return;
    };
    tokio::spawn(async move {
        let _permit = permit;
        let _ = run_shadow_pair(&db, models, &task_type, &query, "shadow", true).await;
    });
}

/// 手动影子评测端点：强制双跑一条请求，返回路由结果与成本对比（不按采样率）。
/// 采样入口见 [`maybe_shadow_sample`]（请求热路径自动采集）。
async fn routing_shadow(State(state): State<AppState>, Json(req): Json<ShadowBody>) -> Json<Value> {
    let fail = |msg: &str| Json(json!({ "ok": false, "error": msg }));
    let models = match state.db.list_models(true) {
        Ok(m) if !m.is_empty() => m,
        Ok(_) => return fail("无可用模型，请先添加"),
        Err(e) => return fail(&e.to_string()),
    };
    let task_type = req.task_type.unwrap_or_default();
    match run_shadow_pair(&state.db, models, &task_type, &req.query, "shadow", false).await {
        Ok(r) => Json(json!({
            "ok": true,
            "task_type": r.task_type,
            "routed_model": r.routed_model,
            "baseline_model": r.baseline_model,
            "routed_cost": r.routed_cost,
            "baseline_cost": r.baseline_cost,
            "saved": (r.baseline_cost - r.routed_cost).max(0.0),
        })),
        Err(e) => fail(&e),
    }
}

/// 影子评测配置与已采集样本数（AIQ 重放入口）。
async fn routing_shadow_status(State(state): State<AppState>) -> Json<Value> {
    let ratio = config::shadow_ratio(&state.db);
    let baseline = state
        .db
        .get_setting("routing.shadow_baseline")
        .ok()
        .flatten();
    let samples = state.db.count_routing_calibration().unwrap_or(0);
    Json(json!({ "ratio": ratio, "baseline": baseline, "samples": samples }))
}

/// GET /api/routing/review —— 最近一份路由体检报告（N2.a：三线成本/质量、AIQ、
/// 节省额、样本数、预算档触发分布、权重建议）。
async fn routing_review(State(state): State<AppState>) -> Result<Json<Value>> {
    match state.db.latest_policy_review()? {
        Some(r) => Ok(Json(json!({
            "ok": true,
            "id": r.id,
            "created_at": r.created_at,
            "samples": r.samples,
            "weak": { "cost": r.weak_cost, "quality": r.weak_quality },
            "current": { "cost": r.cur_cost, "quality": r.cur_quality },
            "strong": { "cost": r.strong_cost, "quality": r.strong_quality },
            "aiq": r.aiq,
            "saved_pct": r.saved_pct,
            "conclusion": r.conclusion,
            "budget_tiers": serde_json::from_str::<Value>(&r.budget_tiers_json).unwrap_or(json!({})),
            "suggestions": serde_json::from_str::<Value>(&r.suggestions_json).unwrap_or(json!([])),
        }))),
        None => Ok(Json(json!({
            "ok": false,
            "error": "暂无体检报告——POST /api/routing/review/refresh 立即生成（需影子样本）",
        }))),
    }
}

/// POST /api/routing/review/refresh —— 手动跑一轮体检（幂等追加一份报告）。
async fn routing_review_refresh(State(state): State<AppState>) -> Result<Json<Value>> {
    Ok(Json(crate::review::run_review(&state.db).await?))
}

/// POST /api/routing/review/adopt —— 采纳建议权重 → upsert routing_policy。
/// body: {"task_type": "coding"} 采纳单个；{} 采纳全部。人工审查点，不自动生效。
async fn routing_review_adopt(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let tt = body.get("task_type").and_then(|v| v.as_str());
    Ok(Json(crate::review::adopt_suggestions(&state.db, tt)?))
}

// ── Private helpers ──

/// 分类器选择：注册表驱动（P0.d，去名称硬编码）——
/// 分类是 easy 任务，取能力档最低、价最便宜的 active 模型；并列取名序稳定。
pub(crate) fn pick_classifier(models: &[Model]) -> Option<ModelSpec> {
    let mut pool: Vec<&Model> = models.iter().collect();
    pool.sort_by(|a, b| {
        a.capability_tier
            .cmp(&b.capability_tier)
            .then(
                a.input_cost_per_token
                    .partial_cmp(&b.input_cost_per_token)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(a.name.cmp(&b.name))
    });
    pool.first().map(|m| ModelSpec::from(*m))
}

fn blocked_response(sec: &SecurityReport) -> Response {
    let body = json!({
        "error": true,
        "block_reason": sec.block_reason,
        "detail": sec.pii,
    });
    Response::builder()
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream"),
        )
        .body(Body::from(format!("data: {}\n\n", body)))
        .unwrap()
}

/// SSE 格式的单事件错误响应（保持前端 chat 流的错误解析一致）
fn sse_error(detail: &str) -> Response {
    let body = json!({ "error": true, "detail": detail });
    Response::builder()
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream"),
        )
        .body(Body::from(format!("data: {}\n\n", body)))
        .unwrap()
}

fn err_response(e: AppError) -> Response {
    let status = StatusCode::from_u16(e.status_code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(json!({ "error": e.to_string() }))).into_response()
}

#[cfg(test)]
mod reconcile_report_tests {
    use super::read_reconcile_report;
    use serde_json::json;

    fn tmp_path(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("lloom_b2_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir.join(format!("{tag}.json"))
    }

    #[test]
    fn reconciled_report_projects_badge_fields() {
        let path = tmp_path("reconciled");
        std::fs::write(
            &path,
            json!({
                "generated_at": "2026-09-15T08:57:12Z",
                "total": {
                    "bill_cny": 2.47, "local_cny": 2.47, "dev_cny": 0.0,
                    "dev_pct": -0.0, "models_matched": 2, "models_ok": 2,
                    "verdict": "已对账"
                }
            })
            .to_string(),
        )
        .unwrap();
        let out = read_reconcile_report(&path);
        assert_eq!(out["reconciled"], json!(true));
        assert_eq!(out["verdict"], json!("已对账"));
        assert_eq!(out["models_matched"], json!(2));
        assert_eq!(out["models_ok"], json!(2));
        assert_eq!(out["dev_pct"], json!(-0.0));
        assert_eq!(out["generated_at"], json!("2026-09-15T08:57:12Z"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn deviating_report_is_not_reconciled() {
        let path = tmp_path("deviate");
        std::fs::write(
            &path,
            json!({
                "generated_at": "2026-09-15T08:57:12Z",
                "total": {"dev_pct": -4.2, "models_matched": 2, "models_ok": 1,
                          "verdict": "有偏差"}
            })
            .to_string(),
        )
        .unwrap();
        let out = read_reconcile_report(&path);
        assert_eq!(out["reconciled"], json!(false));
        assert_eq!(out["verdict"], json!("有偏差"));
        assert_eq!(out["dev_pct"], json!(-4.2));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_or_corrupt_file_falls_back_to_not_reconciled() {
        let missing = read_reconcile_report(&tmp_path("no_such_file_here"));
        assert_eq!(missing["reconciled"], json!(false));
        assert_eq!(missing["verdict"], json!(""));

        let path = tmp_path("corrupt");
        std::fs::write(&path, "{ not json").unwrap();
        let corrupt = read_reconcile_report(&path);
        assert_eq!(corrupt["reconciled"], json!(false));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn report_without_total_is_not_reconciled() {
        let path = tmp_path("nototal");
        std::fs::write(&path, json!({"generated_at": "x"}).to_string()).unwrap();
        let out = read_reconcile_report(&path);
        assert_eq!(out["reconciled"], json!(false));
        assert_eq!(out["models_matched"], json!(0));
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod message_validation_tests {
    use super::*;
    use serde_json::json;

    /// 护栏（2026-09-18 边缘测试发现）：畸形 messages 曾穿透到 litellm 才报英文错误。
    #[test]
    fn validate_messages_rejects_malformed() {
        assert!(validate_messages(&[]).is_err(), "空数组拒收");
        assert!(
            validate_messages(&[json!({"role": "admin", "content": "hi"})]).is_err(),
            "非法 role 拒收"
        );
        assert!(
            validate_messages(&[json!({"role": "user", "content": {"a": 1}})]).is_err(),
            "object content 拒收"
        );
        assert!(
            validate_messages(&[json!({"role": "user", "content": 42})]).is_err(),
            "数字 content 拒收"
        );
        // 合法形状放行：字符串 / 多模态分段数组 / content 缺省
        assert!(validate_messages(&[json!({"role": "user", "content": "hi"})]).is_ok());
        assert!(validate_messages(&[
            json!({"role": "user", "content": [{"type": "text", "text": "hi"}]})
        ])
        .is_ok());
        assert!(validate_messages(&[json!({"role": "assistant", "content": null})]).is_ok());
    }
}
