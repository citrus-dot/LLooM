//! Runtime configuration — install dir, data dir, ports, path resolution.
//!
//! 配置优先级链（高 → 低）：
//! **CLI 参数**（`CliOverrides`，main 解析后 `init_cli_overrides` 注入一次）
//! → **环境变量**（含启动时从 `.env` 注入的部分）→ **代码默认值**。
//! 动态运行时调参（健康阈值/信号权重等）走 SQLite settings KV，不在此层。

pub const DEFAULT_WEB_PORT: u16 = 7861;

// ── CLI 覆盖层 ──

mod cli {
    use std::sync::OnceLock;

    /// CLI 覆盖层：仅承载启动参数能显式给定的项；`None` 表示未指定、回落 env 链。
    #[derive(Debug, Default, Clone)]
    pub struct CliOverrides {
        pub web_port: Option<u16>,
        pub bind: Option<String>,
    }

    static CLI_OVERRIDES: OnceLock<CliOverrides> = OnceLock::new();

    /// main() 在解析启动参数后调用一次（进程生命周期内不可重复设置）。
    pub fn init_cli_overrides(o: CliOverrides) {
        let _ = CLI_OVERRIDES.set(o);
    }

    pub(crate) fn overrides() -> &'static CliOverrides {
        CLI_OVERRIDES.get_or_init(CliOverrides::default)
    }
}
pub use cli::*;

// ── settings KV（运行时动态调参，落 SQLite） ──

mod settings {
    const DEFAULT_SHADOW_RATIO: f64 = 0.10;
    const DEFAULT_HEALTH_FAIL_WINDOW: i64 = 5;
    const DEFAULT_HEALTH_DEGRADED_FAILS: u32 = 2;
    const DEFAULT_HEALTH_DOWN_CONSECUTIVE: u32 = 3;
    const DEFAULT_HEALTH_CIRCUIT_THRESHOLD: u32 = 5;
    const DEFAULT_HEALTH_PROBE_SEC: u64 = 60;
    const MIN_HEALTH_PROBE_SEC: u64 = 5;
    const MAX_HEALTH_PROBE_SEC: u64 = 86_400;

    fn setting(db: &crate::db::Db, key: &str) -> Option<String> {
        db.get_setting(key).ok().flatten()
    }

    /// P1.d 影子采样率（0..1，默认 0.10）：命中时对请求做「路由选择 × 强基线」双跑。
    /// 存 settings `routing.shadow_ratio`（可零成本关闭）。
    pub fn shadow_ratio(db: &crate::db::Db) -> f64 {
        setting(db, "routing.shadow_ratio")
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(DEFAULT_SHADOW_RATIO)
            .clamp(0.0, 1.0)
    }

    // P3 健康感知（ROUTING-PLAN §P3）：阈值全部走 settings KV，可在设置页运行时调整；
    // 默认值对应「滑窗 5 内 ≥2 失败降级、连续 3 失败宕机、连续 5 失败熔断」的自适应口径。

    /// 滑窗大小（保留最近 n 次 outcomes）。默认 5。
    pub fn health_fail_window(db: &crate::db::Db) -> i64 {
        setting(db, "health.fail_window")
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(DEFAULT_HEALTH_FAIL_WINDOW)
            .clamp(1, 1000)
    }

    /// 滑窗内达到该失败数 → degraded。默认 2。
    pub fn health_degraded_fails(db: &crate::db::Db) -> u32 {
        setting(db, "health.degraded_fails")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(DEFAULT_HEALTH_DEGRADED_FAILS)
            .clamp(1, 1000)
    }

    /// 连续失败达该数 → down（状态机转移）。默认 3。
    pub fn health_down_consecutive(db: &crate::db::Db) -> u32 {
        setting(db, "health.down_consecutive")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(DEFAULT_HEALTH_DOWN_CONSECUTIVE)
            .clamp(1, 10000)
    }

    /// 熔断阈值：连续失败达该数强制 down（安全网，通常 ≥ down_consecutive）。默认 5。
    pub fn health_circuit_threshold(db: &crate::db::Db) -> u32 {
        setting(db, "health.circuit_threshold")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(DEFAULT_HEALTH_CIRCUIT_THRESHOLD)
            .clamp(1, 10000)
    }

    /// 主动探测间隔（秒）：对 `down`/`degraded` 模型发最小请求试探。默认 60。
    pub fn health_probe_sec(db: &crate::db::Db) -> u64 {
        setting(db, "health.probe_sec")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(DEFAULT_HEALTH_PROBE_SEC)
            .clamp(MIN_HEALTH_PROBE_SEC, MAX_HEALTH_PROBE_SEC)
    }
}
pub use settings::*;

// ── 路径解析 ──

mod paths {
    use std::path::PathBuf;

    /// Root install dir. Defaults to `LLOOM_INSTALL_DIR` or `.`.
    pub fn install_dir() -> PathBuf {
        PathBuf::from(std::env::var("LLOOM_INSTALL_DIR").unwrap_or_else(|_| ".".to_string()))
    }

    /// Data dir for SQLite / conversations / logs. Defaults to `{install_dir}/data`.
    pub fn data_dir() -> PathBuf {
        let dir = match std::env::var("LLOOM_DATA_DIR") {
            Ok(v) if !v.is_empty() => PathBuf::from(v),
            _ => install_dir().join("data"),
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            crate::logging::error("config", &format!("failed to create data dir {dir:?}: {e}"));
        }
        dir
    }

    pub fn db_path() -> PathBuf {
        data_dir().join("lloom.db")
    }

    pub fn conversations_dir() -> PathBuf {
        let dir = data_dir().join("conversations");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            crate::logging::error(
                "config",
                &format!("failed to create conversations dir {dir:?}: {e}"),
            );
        }
        dir
    }

    pub fn log_dir() -> PathBuf {
        data_dir().join("logs")
    }

    pub fn env_file_path() -> PathBuf {
        install_dir().join(".env")
    }

    /// Locate the built frontend (React `dist/` or legacy single `index.html`).
    pub fn ui_dir() -> Option<PathBuf> {
        let candidates = [
            install_dir().join("webui/dist"),
            install_dir().join("resources/webui/dist"),
            install_dir().join("resources/ui"),
            install_dir().join("../../webui/dist"),
            install_dir().join("../../webui"),
            PathBuf::from("webui/dist"),
            PathBuf::from("webui"),
            PathBuf::from("ui"),
        ];
        for c in candidates.iter() {
            if c.join("index.html").exists() {
                return Some(c.clone());
            }
        }
        None
    }

    /// Locate the bundled Ollama binary, falling back to PATH.
    pub fn ollama_binary_path() -> String {
        for sub in &["resources", ""] {
            let bin = install_dir().join(sub).join("ollama");
            if bin.exists() && bin.is_file() {
                return bin.to_string_lossy().to_string();
            }
        }
        "ollama".to_string()
    }

    /// Resolve install dir across dev / portable / deb layouts.
    pub fn resolve_install_dir() -> PathBuf {
        if let Ok(d) = std::env::var("LLOOM_INSTALL_DIR") {
            if !d.is_empty() {
                return canonical(PathBuf::from(d));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            if cwd.join("Cargo.toml").exists() {
                return canonical(cwd);
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if dir.join("resources/webui/dist/index.html").exists() {
                    return canonical(dir.to_path_buf());
                }
            }
        }
        let deb = PathBuf::from("/usr/lib/LLooM");
        if deb.join("resources/webui/dist/index.html").exists() {
            return deb;
        }
        canonical(PathBuf::from("."))
    }

    /// Normalize a path by resolving `..` and symlinks; falls back to the input.
    fn canonical(p: PathBuf) -> PathBuf {
        std::fs::canonicalize(&p).unwrap_or(p)
    }
}
pub use paths::*;

// ── 端口 / URL / 绑定地址 ──

mod net {
    use super::*;

    pub fn web_port() -> u16 {
        web_port_with(overrides(), std::env::var("LLOOM_WEB_PORT").ok().as_deref())
    }

    pub(crate) fn web_port_with(over: &CliOverrides, web_port_env: Option<&str>) -> u16 {
        over.web_port
            .or_else(|| web_port_env.and_then(|p| p.parse().ok()))
            .unwrap_or(DEFAULT_WEB_PORT)
    }

    /// N1/O2 收尾：REST 服务器默认只绑环回（本地工具，默认关闭局域网暴露）。
    /// 需要局域网访问时显式给 `--bind 0.0.0.0` 或设 `LLOOM_BIND=0.0.0.0`；
    /// 启动前须先在 WebUI 创建下游 API Key（见 server::non_loopback_bind_permitted）。
    pub fn bind_addr() -> String {
        bind_addr_with(overrides(), std::env::var("LLOOM_BIND").ok().as_deref())
    }

    pub(crate) fn bind_addr_with(over: &CliOverrides, bind_env: Option<&str>) -> String {
        over.bind
            .clone()
            .or_else(|| {
                bind_env
                    .map(str::to_string)
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_else(|| "127.0.0.1".to_string())
    }
}
pub use net::*;

// ── .env / 密钥解析 ──

mod env {
    use std::path::Path;

    use super::*;

    /// Read a `.env` file into a map.
    pub fn read_env() -> std::collections::HashMap<String, String> {
        let mut result = std::collections::HashMap::new();
        if let Ok(content) = std::fs::read_to_string(env_file_path()) {
            for line in content.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((key, value)) = line.split_once('=') {
                    result.insert(key.trim().to_string(), value.trim().to_string());
                }
            }
        }
        result
    }

    /// Load `.env` into the current process environment so that subprocesses
    /// (Ollama) inherit the variables. Existing env vars take precedence.
    pub fn load_env() {
        for (k, v) in read_env() {
            if std::env::var(&k).is_err() {
                std::env::set_var(k, v);
            }
        }
    }

    /// Return true when a stored API key string looks like an environment
    /// variable name (e.g. `OPENAI_API_KEY`) rather than a literal secret.
    pub fn looks_like_env_var_name(value: &str) -> bool {
        if value.is_empty() || value.starts_with("sk-") {
            return false;
        }
        let mut chars = value.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        (first.is_ascii_uppercase() || first == '_')
            && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    }

    /// Resolve an API key for a model: value of `api_key_env` var, or the literal
    /// value if it looks like a key (not an env var name).
    pub fn api_key_for(api_key_env: &str) -> String {
        if api_key_env.is_empty() {
            return String::new();
        }
        if !looks_like_env_var_name(api_key_env) {
            return api_key_env.to_string();
        }
        std::env::var(api_key_env).unwrap_or_default()
    }

    /// Resolve a value that may be either a literal (e.g. an URL) or an env var name.
    /// Used for `api_base` stored in the DB as `DASHSCOPE_API_BASE` etc.
    pub fn resolve_env_or_literal(value: &str) -> String {
        if value.is_empty() {
            return String::new();
        }
        // Treat as env var name if it looks like one: all uppercase, contains underscore, no spaces/slashes/colons.
        let looks_like_env = value.chars().all(|c| c.is_ascii_uppercase() || c == '_')
            && value.contains('_')
            && !value.chars().any(|c| c.is_ascii_whitespace());
        if looks_like_env {
            std::env::var(value).unwrap_or_default()
        } else {
            value.to_string()
        }
    }

    /// A value that can be a literal or a path. No-op; kept for API symmetry.
    pub fn is_absolute(p: &str) -> bool {
        Path::new(p).is_absolute()
    }
}
pub use env::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_port_precedence() {
        // 默认值
        assert_eq!(
            web_port_with(&CliOverrides::default(), None),
            DEFAULT_WEB_PORT
        );
        // env > 默认
        assert_eq!(web_port_with(&CliOverrides::default(), Some("8080")), 8080);
        // CLI > env > 默认
        let over = CliOverrides {
            web_port: Some(9090),
            ..Default::default()
        };
        assert_eq!(web_port_with(&over, Some("8080")), 9090);
        // 非法 env 回落默认
        assert_eq!(
            web_port_with(&CliOverrides::default(), Some("not-a-port")),
            DEFAULT_WEB_PORT
        );
    }

    #[test]
    fn bind_addr_precedence() {
        assert_eq!(bind_addr_with(&CliOverrides::default(), None), "127.0.0.1");
        assert_eq!(
            bind_addr_with(&CliOverrides::default(), Some("0.0.0.0")),
            "0.0.0.0"
        );
        let over = CliOverrides {
            bind: Some("192.168.1.10".into()),
            ..Default::default()
        };
        assert_eq!(bind_addr_with(&over, Some("0.0.0.0")), "192.168.1.10");
        // 空 env 视为未设置
        assert_eq!(
            bind_addr_with(&CliOverrides::default(), Some("  ")),
            "127.0.0.1"
        );
    }
}
