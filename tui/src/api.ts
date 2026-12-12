// LLooM TUI REST client — all data flows through the lloom-server REST API.

declare const process: { env: Record<string, string | undefined> }

const BASE = (process.env.LLOOM_SERVER_URL || `http://127.0.0.1:${process.env.LLOOM_WEB_PORT || "7861"}`).replace(/\/$/, "")

/**
 * 校验并返回服务端 URL（SSRF 防线：URL 必须可解析、仅 http/https、
 * 主机必须显式来自用户配置的 LLOOM_SERVER_URL 或环回地址）。
 * 服务端 /api/* 管理面只对本机开放（见 server.rs remote_api_guard），
 * 远程主机上的 /api 请求必然 403，这里提前拦截给出可读错误。
 */
function serverUrl(path: string): string {
  const url = new URL(`${BASE}${path}`)
  if (url.protocol !== "http:" && url.protocol !== "https:") {
    throw new Error(`LLOOM_SERVER_URL 协议必须是 http/https，当前为 ${url.protocol}`)
  }
  const host = url.hostname
  const loopback = host === "localhost" || host === "127.0.0.1" || host === "[::1]" || host === "::1"
  const explicit = Boolean(process.env.LLOOM_SERVER_URL)
  if (!loopback && !explicit) {
    throw new Error(`拒绝请求非环回主机 ${host}：未显式配置 LLOOM_SERVER_URL`)
  }
  return url.toString()
}

export interface ServiceStatus {
  name: string
  status: string
  healthy: boolean
  detail?: string
}

export interface ServicesStatus {
  services: ServiceStatus[]
  total: number
  healthy: number
}

export interface Model {
  id?: number
  name: string
  /** "local" | "cloud" */
  kind: string
  /** local only: "ollama" | "openai" */
  compat?: string
  /** cloud only: dashscope / openai / anthropic / custom */
  provider?: string
  provider_model: string
  api_base?: string
  /** 掩码输出（****tail）；未配置时为空串 */
  api_key?: string
  input_cost_per_token: number
  output_cost_per_token: number
  task_type: string
  rpm?: number
  is_active?: number
  is_local?: boolean
  health_state?: string
}

/** POST /api/models 入参（kind: local|cloud）。*/
export interface ModelCreatePayload {
  name: string
  kind: "local" | "cloud"
  compat?: string
  provider?: string
  api_base?: string
  api_key?: string
  provider_model?: string
  task_type?: string
  input_cost_per_token?: number
  output_cost_per_token?: number
  rpm?: number
}

/** PUT /api/models/{name} 入参：全部可选；api_key 传回 **** 掩码 = 保持原值。*/
export interface ModelPatchPayload {
  kind?: "local" | "cloud"
  compat?: string
  provider?: string
  api_base?: string
  api_key?: string
  provider_model?: string
  task_type?: string
  input_cost_per_token?: number
  output_cost_per_token?: number
}

export interface UsageRow {
  model_name: string
  total_input_tokens: number
  total_output_tokens: number
  total_cost: number
  request_count: number
  cache_hits: number
}

export interface Conversation {
  id: string
  title: string
  message_count: number
}

export interface ChatMessage {
  role: string
  content: string
}

async function get<T>(path: string): Promise<T> {
  const res = await fetch(serverUrl(path))
  if (!res.ok) throw new Error(`HTTP ${res.status}`)
  return res.json() as Promise<T>
}

async function post<T>(path: string, body?: unknown): Promise<T> {
  const res = await fetch(serverUrl(path), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: body === undefined ? "{}" : JSON.stringify(body),
  })
  if (!res.ok) throw new Error(`HTTP ${res.status}`)
  return res.json() as Promise<T>
}

async function del<T>(path: string): Promise<T> {
  const res = await fetch(serverUrl(path), { method: "DELETE" })
  if (!res.ok) throw new Error(`HTTP ${res.status}`)
  return res.json() as Promise<T>
}

async function put<T>(path: string, body: unknown): Promise<T> {
  const res = await fetch(serverUrl(path), {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  })
  if (!res.ok) throw new Error(`HTTP ${res.status}`)
  return res.json() as Promise<T>
}

export async function getServicesStatus(): Promise<ServicesStatus> {
  return get("/api/services/status")
}

export async function getModels(): Promise<{ models: Model[] }> {
  return get("/api/models")
}

export async function addModel(m: ModelCreatePayload): Promise<{ id: number }> {
  return post("/api/models", m)
}

export async function deleteModel(name: string): Promise<{ deleted: boolean }> {
  return del(`/api/models/${encodeURIComponent(name)}`)
}

export async function updateModel(name: string, patch: ModelPatchPayload): Promise<{ updated: boolean }> {
  return fetch(serverUrl(`/api/models/${encodeURIComponent(name)}`), {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(patch),
  }).then((res) => {
    if (!res.ok) throw new Error(`HTTP ${res.status}`)
    return res.json()
  })
}

export async function getStats(): Promise<{ total_spend: number; model_count: number; cache_enabled: boolean }> {
  return get("/api/stats")
}

export async function getUsage(): Promise<{ usage: UsageRow[]; total_spend: number }> {
  return get("/api/usage")
}

export async function getBudgets(): Promise<{ budgets: { scope: string; scope_id: string; max_budget: number; duration?: string }[] }> {
  return get("/api/budgets")
}

// ── OpenAI 兼容代理接入（N1 向导） ──

/** GET /api/proxy/config 响应：接入信息（token 只回掩码，永不回明文）。 */
export interface ProxyConfig {
  /** 形如 http://127.0.0.1:7861/v1 */
  base_url: string
  /** 实际绑定地址（0.0.0.0 = 局域网可达） */
  bind: string
  web_port: number
  /** true = 已创建 Key，客户端必须带 Bearer */
  auth_enabled: boolean
  key_count: number
}

export async function getProxyConfig(): Promise<ProxyConfig> {
  return get("/api/proxy/config")
}

export interface ProxySelftestResult {
  ok: boolean
  http?: number
  models?: number
  latency_ms?: number
  detail: string
}

/** POST /api/proxy/selftest：服务端环回自测 /v1/models。 */
export async function proxySelftest(): Promise<ProxySelftestResult> {
  return post("/api/proxy/selftest")
}

export async function setBudget(scope: string, scopeId: string, maxBudget: number, duration: string): Promise<{ set: boolean }> {
  return post("/api/budgets", { scope, scope_id: scopeId, max_budget: maxBudget, duration })
}

export async function checkBudget(scope: string, scopeId: string): Promise<{ within_budget: boolean; spent: number; budget: { max_budget: number } | null }> {
  return get(`/api/budgets/check?scope=${encodeURIComponent(scope)}&scope_id=${encodeURIComponent(scopeId)}`)
}

export async function deleteBudget(scope: string, scopeId: string): Promise<{ deleted: boolean }> {
  return fetch(serverUrl(`/api/budgets?scope=${encodeURIComponent(scope)}&scope_id=${encodeURIComponent(scopeId)}`), { method: "DELETE" })
    .then((res) => {
      if (!res.ok) throw new Error(`HTTP ${res.status}`)
      return res.json()
    })
}

export async function listConversations(): Promise<{ conversations: Conversation[] }> {
  return get("/api/conversations")
}

export async function loadConversation(id: string): Promise<{ messages: ChatMessage[]; title: string }> {
  return get(`/api/conversations/${encodeURIComponent(id)}`)
}

export async function saveConversation(c: { id?: string; title?: string; messages: ChatMessage[] }): Promise<{ id: string }> {
  return post("/api/conversations", c)
}

export async function deleteConversation(id: string): Promise<{ deleted: boolean }> {
  return del(`/api/conversations/${encodeURIComponent(id)}`)
}

export async function renameConversation(id: string, title: string): Promise<{ id: string; renamed: boolean }> {
  return fetch(serverUrl(`/api/conversations/${encodeURIComponent(id)}`), {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ title }),
  }).then((res) => {
    if (!res.ok) throw new Error(`HTTP ${res.status}`)
    return res.json()
  })
}

// SSE chat stream → full response text
export async function chatStream(messages: ChatMessage[]): Promise<string> {
  const res = await fetch(serverUrl("/api/chat/stream"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ messages }),
  })
  if (!res.ok) throw new Error(`HTTP ${res.status}: ${await res.text()}`)
  const text = await res.text()
  let out = ""
  let completed = ""
  for (const line of text.split("\n")) {
    if (line.startsWith("data: ")) {
      try {
        const v = JSON.parse(line.slice(6))
        if (v.error) throw new Error(v.detail || "模型调用失败")
        if (v.chunk) out += v.chunk
        if (v.done && typeof v.content === "string") completed = v.content
      } catch (e) {
        if (e instanceof SyntaxError) continue
        throw e
      }
    }
  }
  return completed || out
}

// SSE orchestrate stream → parsed events
export interface SseEvent {
  event: string
  data: any
}

/**
 * Stream the orchestrate SSE, calling `onEvent` for each event as it arrives
 * (true streaming — token deltas surface immediately). Returns all events too.
 */
export async function orchestrateStream(
  query: string,
  history: ChatMessage[] = [],
  onEvent?: (ev: SseEvent) => void,
): Promise<SseEvent[]> {
  const res = await fetch(serverUrl("/api/orchestrate/stream"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ query, history }),
  })
  if (!res.ok) throw new Error(`HTTP ${res.status}: ${await res.text()}`)
  if (!res.body) {
    const text = await res.text()
    return parseSse(text, onEvent)
  }
  const reader = res.body.getReader()
  const decoder = new TextDecoder("utf-8", { fatal: false })
  const events: SseEvent[] = []
  const feed = createSseFeed((ev) => {
    events.push(ev)
    onEvent?.(ev)
  })
  let buf = ""
  try {
    while (true) {
      const { done, value } = await reader.read()
      if (done) break
      buf += decoder.decode(value, { stream: true })
      let idx: number
      while ((idx = buf.indexOf("\n")) >= 0) {
        const line = buf.slice(0, idx).replace(/\r$/, "")
        buf = buf.slice(idx + 1)
        feed.line(line)
      }
    }
    buf += decoder.decode()
    if (buf) feed.line(buf.replace(/\r$/, ""))
    feed.flush()
  } finally {
    reader.releaseLock()
  }
  return events
}

function createSseFeed(emit: (ev: SseEvent) => void) {
  let eventName = ""
  let dataLines: string[] = []
  const flush = () => {
    if (dataLines.length === 0) {
      eventName = ""
      return
    }
    const raw = dataLines.join("\n")
    const name = eventName || "message"
    eventName = ""
    dataLines = []
    if (raw === "[DONE]") return
    try {
      emit({ event: name, data: JSON.parse(raw) })
    } catch {
      // Ignore malformed JSON frames without crashing the stream.
    }
  }
  return {
    line(rawLine: string) {
      if (rawLine === "") {
        flush()
        return
      }
      if (rawLine.startsWith(":")) return
      if (rawLine.startsWith("event:")) {
        eventName = rawLine.slice(6).trim()
      } else if (rawLine.startsWith("data:")) {
        const v = rawLine.slice(5)
        dataLines.push(v.startsWith(" ") ? v.slice(1) : v)
      }
    },
    flush,
  }
}

function parseSse(text: string, onEvent?: (ev: SseEvent) => void): SseEvent[] {
  const events: SseEvent[] = []
  const feed = createSseFeed((ev) => {
    events.push(ev)
    onEvent?.(ev)
  })
  for (const line of text.split("\n")) {
    feed.line(line.replace(/\r$/, ""))
  }
  feed.flush()
  return events
}
