//! Typed REST + SSE client for lloom-server.

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Notify};

#[derive(Clone)]
pub struct ApiClient {
    base: String,
    http: reqwest::Client,
    stream_http: reqwest::Client,
    api_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceStatus {
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub healthy: bool,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServicesStatus {
    #[serde(default)]
    pub services: Vec<ServiceStatus>,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub healthy: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModelItem {
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub compat: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub task_type: String,
    #[serde(default)]
    pub input_cost_per_token: f64,
    #[serde(default)]
    pub output_cost_per_token: f64,
    #[serde(default = "default_active")]
    pub is_active: i64,
    #[serde(default)]
    pub health_state: Option<String>,
}

fn default_active() -> i64 {
    1
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelCreatePayload {
    pub name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compat: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UsageRow {
    pub model_name: String,
    #[serde(default)]
    pub total_input_tokens: i64,
    #[serde(default)]
    pub total_output_tokens: i64,
    #[serde(default)]
    pub total_cost: f64,
    #[serde(default)]
    pub request_count: i64,
    #[serde(default)]
    pub cache_hits: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UsageResponse {
    #[serde(default)]
    pub usage: Vec<UsageRow>,
    #[serde(default)]
    pub total_spend: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StatsResponse {
    #[serde(default)]
    pub total_spend: f64,
    #[serde(default)]
    pub model_count: usize,
    #[serde(default)]
    pub cache_enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BudgetItem {
    pub scope: String,
    pub scope_id: String,
    pub max_budget: f64,
    #[serde(default)]
    pub duration: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConversationSummary {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub message_count: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StoredMessage {
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub meta: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConversationDetail {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub messages: Vec<StoredMessage>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiKeyItem {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub key_prefix: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub rpm: i64,
    #[serde(default)]
    pub quota_usd: Option<f64>,
    #[serde(default)]
    pub used_usd: f64,
}

#[derive(Debug, Clone)]
pub struct SseEvent {
    pub event: String,
    pub data: Value,
}

pub enum StreamMessage {
    Event(SseEvent),
    Error(String),
    Finished,
    Aborted,
}

impl ApiClient {
    pub fn new(server_url: Option<String>, api_key: Option<String>) -> Result<Self, String> {
        let explicit = server_url.is_some() || std::env::var("LLOOM_SERVER_URL").is_ok();
        let raw = server_url
            .or_else(|| std::env::var("LLOOM_SERVER_URL").ok())
            .unwrap_or_else(|| {
                let port = std::env::var("LLOOM_WEB_PORT").unwrap_or_else(|_| "7861".into());
                format!("http://127.0.0.1:{port}")
            });
        let base = raw.trim_end_matches('/').to_string();
        let parsed = reqwest::Url::parse(&base)
            .map_err(|e| format!("无效的服务端 URL '{base}': {e}"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(format!(
                "LLOOM_SERVER_URL 仅支持 http/https，收到 {}",
                parsed.scheme()
            ));
        }
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        let loopback = matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "::1");
        if !loopback && !explicit {
            return Err(format!(
                "拒绝连接非环回主机 '{host}'：请显式指定 --server 或 LLOOM_SERVER_URL"
            ));
        }

        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("HTTP client 初始化失败: {e}"))?;
        let stream_http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(180))
            .build()
            .map_err(|e| format!("Stream HTTP client 初始化失败: {e}"))?;

        Ok(Self {
            base,
            http,
            stream_http,
            api_key: api_key.or_else(|| std::env::var("LLOOM_API_KEY").ok()),
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    fn apply_auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(ref key) = self.api_key {
            req.bearer_auth(key)
        } else {
            req
        }
    }

    async fn parse_response<T: for<'de> Deserialize<'de>>(
        res: reqwest::Response,
    ) -> Result<T, String> {
        let status = res.status();
        let text = res
            .text()
            .await
            .map_err(|e| format!("读取响应失败: {e}"))?;
        if !status.is_success() {
            return Err(extract_error_message(status.as_u16(), &text));
        }
        serde_json::from_str(&text).map_err(|e| format!("解析 JSON 失败: {e}"))
    }

    async fn get<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T, String> {
        let res = self
            .apply_auth(self.http.get(self.url(path)))
            .send()
            .await
            .map_err(format_transport_error)?;
        Self::parse_response(res).await
    }

    async fn post<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: &Value,
    ) -> Result<T, String> {
        let res = self
            .apply_auth(self.http.post(self.url(path)).json(body))
            .send()
            .await
            .map_err(format_transport_error)?;
        Self::parse_response(res).await
    }

    async fn put<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: &Value,
    ) -> Result<T, String> {
        let res = self
            .apply_auth(self.http.put(self.url(path)).json(body))
            .send()
            .await
            .map_err(format_transport_error)?;
        Self::parse_response(res).await
    }

    async fn patch<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: &Value,
    ) -> Result<T, String> {
        let res = self
            .apply_auth(self.http.patch(self.url(path)).json(body))
            .send()
            .await
            .map_err(format_transport_error)?;
        Self::parse_response(res).await
    }

    async fn delete<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T, String> {
        let res = self
            .apply_auth(self.http.delete(self.url(path)))
            .send()
            .await
            .map_err(format_transport_error)?;
        Self::parse_response(res).await
    }

    // ── System & Health ──

    pub async fn health(&self) -> Result<Value, String> {
        self.get("/api/health").await
    }

    pub async fn services_status(&self) -> Result<ServicesStatus, String> {
        self.get("/api/services/status").await
    }

    pub async fn stats(&self) -> Result<StatsResponse, String> {
        self.get("/api/stats").await
    }

    pub async fn runtime_settings(&self) -> Result<Value, String> {
        self.get("/api/settings/runtime").await
    }

    pub async fn update_runtime_settings(&self, patch: &Value) -> Result<Value, String> {
        self.put("/api/settings/runtime", patch).await
    }

    pub async fn open_web(&self) -> Result<Value, String> {
        self.post("/api/system/open-web", &json!({ "url": format!("{}/", self.base) }))
            .await
    }

    // ── Models ──

    pub async fn models(&self) -> Result<Vec<ModelItem>, String> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            models: Vec<ModelItem>,
        }
        Ok(self.get::<Resp>("/api/models").await?.models)
    }

    pub async fn create_model(&self, payload: &ModelCreatePayload) -> Result<Value, String> {
        let body = serde_json::to_value(payload).map_err(|e| e.to_string())?;
        self.post("/api/models", &body).await
    }

    pub async fn update_model(&self, name: &str, patch: &Value) -> Result<Value, String> {
        self.put(&format!("/api/models/{}", urlencode(name)), patch)
            .await
    }

    pub async fn delete_model(&self, name: &str) -> Result<Value, String> {
        self.delete(&format!("/api/models/{}", urlencode(name)))
            .await
    }

    pub async fn probe_model(&self, name: &str) -> Result<Value, String> {
        self.post(&format!("/api/models/{}/probe", urlencode(name)), &json!({}))
            .await
    }

    // ── Usage, Budgets, Pricing ──

    pub async fn usage(&self, since: Option<&str>) -> Result<UsageResponse, String> {
        let path = match since {
            Some(s) if !s.is_empty() => format!("/api/usage?since={}", urlencode(s)),
            _ => "/api/usage".to_string(),
        };
        self.get(&path).await
    }

    pub async fn budgets(&self) -> Result<Vec<BudgetItem>, String> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            budgets: Vec<BudgetItem>,
        }
        Ok(self.get::<Resp>("/api/budgets").await?.budgets)
    }

    pub async fn set_budget(
        &self,
        scope: &str,
        scope_id: &str,
        max_budget: f64,
        duration: &str,
    ) -> Result<Value, String> {
        self.post(
            "/api/budgets",
            &json!({
                "scope": scope,
                "scope_id": scope_id,
                "max_budget": max_budget,
                "duration": duration,
            }),
        )
        .await
    }

    pub async fn delete_budget(&self, scope: &str, scope_id: &str) -> Result<Value, String> {
        self.delete(&format!(
            "/api/budgets?scope={}&scope_id={}",
            urlencode(scope),
            urlencode(scope_id)
        ))
        .await
    }

    pub async fn pricing_specs(&self) -> Result<Value, String> {
        self.get("/api/pricing/specs").await
    }

    pub async fn refresh_pricing(&self) -> Result<Value, String> {
        self.post("/api/pricing/refresh", &json!({})).await
    }

    // ── API Keys ──

    pub async fn api_keys(&self) -> Result<Vec<ApiKeyItem>, String> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            keys: Vec<ApiKeyItem>,
        }
        Ok(self.get::<Resp>("/api/api-keys").await?.keys)
    }

    pub async fn create_api_key(&self, name: &str) -> Result<Value, String> {
        self.post("/api/api-keys", &json!({ "name": name })).await
    }

    pub async fn delete_api_key(&self, id: i64) -> Result<Value, String> {
        self.delete(&format!("/api/api-keys/{id}")).await
    }

    // ── Conversations (two-phase persistence) ──

    pub async fn conversations(&self) -> Result<Vec<ConversationSummary>, String> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            conversations: Vec<ConversationSummary>,
        }
        Ok(self.get::<Resp>("/api/conversations").await?.conversations)
    }

    pub async fn load_conversation(&self, id: &str) -> Result<ConversationDetail, String> {
        self.get(&format!("/api/conversations/{}", urlencode(id)))
            .await
    }

    pub async fn create_conversation(&self, title: &str) -> Result<String, String> {
        let resp: Value = self
            .post(
                "/api/conversations",
                &json!({ "title": title, "messages": [] }),
            )
            .await?;
        resp.get("id")
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or_else(|| "创建会话未返回 id".to_string())
    }

    pub async fn append_message(
        &self,
        conv_id: &str,
        role: &str,
        content: &str,
        meta: Value,
    ) -> Result<i64, String> {
        let resp: Value = self
            .post(
                &format!("/api/conversations/{}/messages", urlencode(conv_id)),
                &json!({ "role": role, "content": content, "meta": meta }),
            )
            .await?;
        resp.get("seq")
            .and_then(Value::as_i64)
            .ok_or_else(|| "追加消息未返回 seq".to_string())
    }

    pub async fn update_message(
        &self,
        conv_id: &str,
        seq: i64,
        content: &str,
        meta: Value,
    ) -> Result<(), String> {
        let _: Value = self
            .patch(
                &format!(
                    "/api/conversations/{}/messages/{seq}",
                    urlencode(conv_id)
                ),
                &json!({ "content": content, "meta": meta }),
            )
            .await?;
        Ok(())
    }

    pub async fn rename_conversation(&self, id: &str, title: &str) -> Result<(), String> {
        let _: Value = self
            .put(
                &format!("/api/conversations/{}", urlencode(id)),
                &json!({ "title": title }),
            )
            .await?;
        Ok(())
    }

    pub async fn delete_conversation(&self, id: &str) -> Result<(), String> {
        let _: Value = self
            .delete(&format!("/api/conversations/{}", urlencode(id)))
            .await?;
        Ok(())
    }

    // ── Streaming Orchestrate SSE ──

    pub fn spawn_orchestrate_stream(
        &self,
        query: String,
        conversation_id: Option<String>,
        pinned_model: Option<String>,
        cancel: Arc<Notify>,
    ) -> mpsc::UnboundedReceiver<StreamMessage> {
        let (tx, rx) = mpsc::unbounded_channel();
        let client = self.clone();
        tokio::spawn(async move {
            let mut body = json!({ "query": query });
            if let Some(cid) = conversation_id {
                body["conversation_id"] = Value::String(cid);
            }
            if let Some(m) = pinned_model.filter(|s| !s.is_empty()) {
                body["model"] = Value::String(m);
            }
            let req = client
                .apply_auth(
                    client
                        .stream_http
                        .post(client.url("/api/orchestrate/stream"))
                        .json(&body),
                )
                .send();
            let res = tokio::select! {
                _ = cancel.notified() => {
                    let _ = tx.send(StreamMessage::Aborted);
                    return;
                }
                r = req => match r {
                    Ok(resp) => resp,
                    Err(e) => {
                        let _ = tx.send(StreamMessage::Error(format_transport_error(e)));
                        return;
                    }
                }
            };
            if !res.status().is_success() {
                let status = res.status().as_u16();
                let text = res.text().await.unwrap_or_default();
                let _ = tx.send(StreamMessage::Error(extract_error_message(status, &text)));
                return;
            }

            let mut bytes = res.bytes_stream();
            let mut parser = SseFrameParser::default();
            let mut raw_buf: Vec<u8> = Vec::new();
            loop {
                let next = tokio::select! {
                    _ = cancel.notified() => {
                        let _ = tx.send(StreamMessage::Aborted);
                        return;
                    }
                    chunk = bytes.next() => chunk,
                };
                let Some(chunk) = next else {
                    break;
                };
                let chunk = match chunk {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = tx.send(StreamMessage::Error(format!("流读取中断: {e}")));
                        return;
                    }
                };
                raw_buf.extend_from_slice(&chunk);
                while let Some(pos) = raw_buf.iter().position(|&b| b == b'\n') {
                    let mut line_bytes: Vec<u8> = raw_buf.drain(..=pos).collect();
                    if line_bytes.ends_with(b"\n") {
                        line_bytes.pop();
                    }
                    if line_bytes.ends_with(b"\r") {
                        line_bytes.pop();
                    }
                    let line = String::from_utf8_lossy(&line_bytes);
                    if let Some(ev) = parser.feed_line(&line) {
                        if tx.send(StreamMessage::Event(ev)).is_err() {
                            return;
                        }
                    }
                }
            }
            if !raw_buf.is_empty() {
                let line = String::from_utf8_lossy(&raw_buf);
                if let Some(ev) = parser.feed_line(line.trim_end_matches('\r')) {
                    let _ = tx.send(StreamMessage::Event(ev));
                }
            }
            if let Some(ev) = parser.flush() {
                let _ = tx.send(StreamMessage::Event(ev));
            }
            let _ = tx.send(StreamMessage::Finished);
        });
        rx
    }
}

/// Spec-compliant SSE frame parser (docs/SSE-CONTRACT.md).
#[derive(Default)]
pub struct SseFrameParser {
    event_name: String,
    data_lines: Vec<String>,
}

impl SseFrameParser {
    pub fn feed_line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            return self.flush();
        }
        if line.starts_with(':') {
            return None;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            self.event_name = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("data:") {
            let value = rest.strip_prefix(' ').unwrap_or(rest);
            self.data_lines.push(value.to_string());
        }
        None
    }

    pub fn flush(&mut self) -> Option<SseEvent> {
        if self.data_lines.is_empty() {
            self.event_name.clear();
            return None;
        }
        let raw = self.data_lines.join("\n");
        let name = if self.event_name.is_empty() {
            "message".to_string()
        } else {
            std::mem::take(&mut self.event_name)
        };
        self.data_lines.clear();
        if raw == "[DONE]" {
            return None;
        }
        let data = serde_json::from_str::<Value>(&raw)
            .unwrap_or_else(|_| json!({ "raw": raw }));
        Some(SseEvent { event: name, data })
    }
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn format_transport_error(err: reqwest::Error) -> String {
    if err.is_connect() {
        format!("无法连接到 lloom-server（请确认服务已启动）: {err}")
    } else if err.is_timeout() {
        format!("请求超时: {err}")
    } else {
        format!("网络错误: {err}")
    }
}

fn extract_error_message(status: u16, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(msg) = v
            .get("error")
            .and_then(Value::as_str)
            .or_else(|| v.pointer("/error/message").and_then(Value::as_str))
            .or_else(|| v.get("detail").and_then(Value::as_str))
            .or_else(|| v.get("message").and_then(Value::as_str))
        {
            return format!("HTTP {status}: {msg}");
        }
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {}", trimmed.chars().take(180).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_parser_handles_named_unnamed_multiline_and_no_space() {
        let mut p = SseFrameParser::default();
        assert!(p.feed_line(": keepalive").is_none());
        assert!(p.feed_line("event:token").is_none());
        assert!(p.feed_line("data:{\"delta\":\"hi\"}").is_none());
        let ev = p.feed_line("").expect("should emit on blank line");
        assert_eq!(ev.event, "token");
        assert_eq!(ev.data["delta"], "hi");

        // Unnamed data-only frame defaults to "message"
        assert!(p.feed_line("data: {\"error\":true,\"detail\":\"boom\"}").is_none());
        let ev2 = p.flush().expect("flush should emit pending frame");
        assert_eq!(ev2.event, "message");
        assert_eq!(ev2.data["detail"], "boom");
    }

    #[test]
    fn urlencode_escapes_reserved_chars() {
        assert_eq!(urlencode("qwen3:8b/v1"), "qwen3%3A8b%2Fv1");
        assert_eq!(urlencode("safe_name-1.0"), "safe_name-1.0");
    }
}
