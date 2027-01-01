//! Codex 百轮自动压缩引擎（移植自 XingchiCompactor / turn-guard.mjs）。
//!
//! 星驰等第三方上游对单个会话的"模型回复轮数"有硬上限（100 轮）。这里负责：
//! - 统计 Responses `input` 里的模型轮数；
//! - 达到阈值（默认 85 轮）时，把前缀的旧轮次折叠成固定的分段摘要（checkpoint），
//!   只保留最近 N 轮原样上下文，让前缀缓存保持一致；
//! - 支持 `handoff` 轻量新会话交接；
//! - 清洗缺失/孤儿 `*_call_output`（转成普通 user 文本消息，无损降级）；
//! - 轮换 `prompt_cache_key`；
//! - `previous_response_id` 增量请求用本地快照还原成完整上下文。
//!
//! 文字细节字符串（摘要模板）与 JS 版保持逐字一致，方便对照。

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use serde_json::{json, Value};

// ============================================================================
// 选项
// ============================================================================

pub const DEFAULT_MAX_TURNS: usize = 85;
pub const DEFAULT_KEEP_RECENT_TURNS: usize = 25;
pub const DEFAULT_HANDOFF_KEEP_TURNS: usize = 12;
pub const DEFAULT_MAX_DIGEST_CHARS: usize = 48_000;

#[derive(Clone, Debug)]
pub struct CompactorOptions {
    pub enabled: bool,
    pub image_guard: bool,
    pub allow_websocket: bool,
    /// true = handoff 模式，false = checkpoint 模式
    pub handoff: bool,
    pub max_turns: usize,
    pub keep_recent_turns: usize,
    pub handoff_keep_turns: usize,
    pub rotate_cache_key: bool,
    pub chunked_digest: bool,
    pub isolate_branch_cache_key: bool,
    pub preserve_additional_tools: bool,
    pub max_digest_chars: usize,
}

impl Default for CompactorOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            image_guard: true,
            allow_websocket: false,
            handoff: false,
            max_turns: DEFAULT_MAX_TURNS,
            keep_recent_turns: DEFAULT_KEEP_RECENT_TURNS,
            handoff_keep_turns: DEFAULT_HANDOFF_KEEP_TURNS,
            rotate_cache_key: true,
            chunked_digest: true,
            isolate_branch_cache_key: true,
            preserve_additional_tools: true,
            max_digest_chars: DEFAULT_MAX_DIGEST_CHARS,
        }
    }
}

fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn clamp_int(val: Option<&Value>, fallback: usize, min: usize, max: usize) -> usize {
    let n = match val {
        Some(Value::Number(num)) => num.as_f64().map(|f| f.trunc() as i64),
        Some(Value::String(s)) => parse_int_prefix(s),
        _ => None,
    };
    match n {
        Some(n) => (n.clamp(min as i64, max as i64)) as usize,
        None => fallback,
    }
}

/// 模拟 JS `parseInt(s, 10)`：跳过前导空白，取可选符号 + 前导数字。
fn parse_int_prefix(s: &str) -> Option<i64> {
    let t = s.trim_start();
    let mut end = 0usize;
    let mut chars = t.char_indices().peekable();
    if let Some(&(_, c)) = chars.peek() {
        if c == '-' || c == '+' {
            end = c.len_utf8();
            chars.next();
        }
    }
    let mut digits = false;
    while let Some(&(i, c)) = chars.peek() {
        if c.is_ascii_digit() {
            digits = true;
            end = i + c.len_utf8();
            chars.next();
        } else {
            break;
        }
    }
    if !digits {
        return None;
    }
    t[..end].parse::<i64>().ok()
}

fn bool_not_false(v: Option<&Value>) -> bool {
    !matches!(v, Some(Value::Bool(false)))
}

impl CompactorOptions {
    /// 与 turn-guard.mjs 的 `resolveOptions` 等价。
    pub fn from_json(raw: &Value) -> Self {
        let src = raw.as_object();
        let get = |k: &str| src.and_then(|o| o.get(k));
        let handoff = get("mode").and_then(Value::as_str) == Some("handoff");
        let max_turns = clamp_int(get("maxTurns"), DEFAULT_MAX_TURNS, 10, 98);
        let max_keep = (max_turns.saturating_sub(2)).max(2);
        let default_keep = if handoff {
            DEFAULT_HANDOFF_KEEP_TURNS
        } else {
            DEFAULT_KEEP_RECENT_TURNS
        };
        let raw_keep = if handoff {
            get("handoffKeepTurns").or_else(|| get("keepRecentTurns"))
        } else {
            get("keepRecentTurns")
        };
        let keep_recent_turns = clamp_int(raw_keep, default_keep.min(max_keep), 2, max_keep);
        Self {
            enabled: bool_not_false(get("enabled")),
            image_guard: bool_not_false(get("imageGuard")),
            allow_websocket: matches!(get("allowWebSocket"), Some(Value::Bool(true))),
            handoff,
            max_turns,
            keep_recent_turns,
            handoff_keep_turns: clamp_int(
                get("handoffKeepTurns"),
                DEFAULT_HANDOFF_KEEP_TURNS,
                2,
                max_keep,
            ),
            rotate_cache_key: bool_not_false(get("rotateCacheKey")),
            chunked_digest: bool_not_false(get("chunkedDigest")),
            isolate_branch_cache_key: bool_not_false(get("isolateBranchCacheKey")),
            preserve_additional_tools: bool_not_false(get("preserveAdditionalTools")),
            max_digest_chars: clamp_int(
                get("maxDigestChars"),
                DEFAULT_MAX_DIGEST_CHARS,
                2000,
                120_000,
            ),
        }
    }

    pub fn load_from_file() -> Self {
        match config_file_path().and_then(|path| std::fs::read_to_string(path).ok()) {
            Some(text) => match serde_json::from_str::<Value>(&text) {
                Ok(v) => Self::from_json(&v),
                Err(_) => Self::default(),
            },
            None => Self::default(),
        }
    }
}

/// 配置目录：与 JS 插件一致，`XINGCHI_COMPACTOR_HOME` 可覆盖（测试/多实例用），
/// 默认 `~/.xingchi-compactor`。
pub fn config_dir() -> Option<std::path::PathBuf> {
    match std::env::var_os("XINGCHI_COMPACTOR_HOME") {
        Some(dir) => Some(std::path::PathBuf::from(dir)),
        None => dirs::home_dir().map(|home| home.join(".xingchi-compactor")),
    }
}

pub fn config_file_path() -> Option<std::path::PathBuf> {
    config_dir().map(|dir| dir.join("config.json"))
}

/// 读取磁盘上的原始配置 JSON；不存在或损坏时返回空对象。
pub fn load_config_json() -> Value {
    config_file_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

/// 把 `CompactorOptions` 序列成与 config.json 同名的规范化 JSON（给设置界面用）。
pub fn normalized_config_json(raw: &Value) -> Value {
    let opts = CompactorOptions::from_json(raw);
    json!({
        "enabled": opts.enabled,
        "imageGuard": opts.image_guard,
        "allowWebSocket": opts.allow_websocket,
        "mode": if opts.handoff { "handoff" } else { "checkpoint" },
        "maxTurns": opts.max_turns,
        "keepRecentTurns": opts.keep_recent_turns,
        "handoffKeepTurns": opts.handoff_keep_turns,
        "rotateCacheKey": opts.rotate_cache_key,
        "chunkedDigest": opts.chunked_digest,
        "isolateBranchCacheKey": opts.isolate_branch_cache_key,
        "preserveAdditionalTools": opts.preserve_additional_tools,
        "maxDigestChars": opts.max_digest_chars,
    })
}

const CONFIG_KEYS: &[&str] = &[
    "enabled",
    "imageGuard",
    "allowWebSocket",
    "mode",
    "maxTurns",
    "keepRecentTurns",
    "handoffKeepTurns",
    "rotateCacheKey",
    "chunkedDigest",
    "isolateBranchCacheKey",
    "preserveAdditionalTools",
    "maxDigestChars",
];

/// 把设置面板提交的字段合并进 `config.json`（保留其他未知字段与顺序），
/// 返回规范化后的完整配置。写入采用「临时文件 + rename」。
pub fn save_config_json(patch: &Value) -> Result<Value, String> {
    let path = config_file_path().ok_or_else(|| "无法确定配置目录".to_string())?;
    let mut stored = load_config_json();
    if !stored.is_object() {
        stored = json!({});
    }
    if let Some(patch_obj) = patch.as_object() {
        let obj = stored.as_object_mut().expect("stored is object");
        for (key, value) in patch_obj {
            if CONFIG_KEYS.contains(&key.as_str()) && !value.is_null() {
                obj.insert(key.clone(), value.clone());
            }
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
    }
    let text = serde_json::to_string_pretty(&stored).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, format!("{text}\n")).map_err(|e| format!("写入配置失败: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("保存配置失败: {e}"))?;
    Ok(normalized_config_json(&stored))
}

// ============================================================================
// 运行统计（与独立版 daemon 的 stats 含义一致；进程内累计，重启清零）
// ============================================================================

static STAT_TOTAL_REQUESTS: AtomicU64 = AtomicU64::new(0);
static STAT_COMPACTED: AtomicU64 = AtomicU64::new(0);
static STAT_LAST_OBSERVED_TURNS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompactorStatsSnapshot {
    pub total_requests: u64,
    pub compacted: u64,
    pub last_observed_turns: u64,
    pub remaining_turns: usize,
}

/// 读取统计快照。`remaining_turns = maxTurns - 最近一次观测到的轮数`（不小于 0）。
pub fn stats_snapshot(opts: &CompactorOptions) -> CompactorStatsSnapshot {
    let last_observed_turns = STAT_LAST_OBSERVED_TURNS.load(Ordering::Relaxed);
    let remaining_turns = (opts.max_turns as u64)
        .saturating_sub(last_observed_turns)
        .min(usize::MAX as u64) as usize;
    CompactorStatsSnapshot {
        total_requests: STAT_TOTAL_REQUESTS.load(Ordering::Relaxed),
        compacted: STAT_COMPACTED.load(Ordering::Relaxed),
        last_observed_turns,
        remaining_turns,
    }
}

#[cfg(test)]
fn reset_stats_for_test() {
    STAT_TOTAL_REQUESTS.store(0, Ordering::Relaxed);
    STAT_COMPACTED.store(0, Ordering::Relaxed);
    STAT_LAST_OBSERVED_TURNS.store(0, Ordering::Relaxed);
}

// ============================================================================
// 类型判定
// ============================================================================

const RESPONSES_MODEL_TYPES: &[&str] = &[
    "reasoning",
    "magpie_reasoning",
    "function_call",
    "custom_tool_call",
    "web_search_call",
    "tool_search_call",
    "local_shell_call",
    "image_generation_call",
    "mcp_call",
    "computer_call",
    "code_interpreter_call",
    "file_search_call",
    "agent_message",
    "compaction",
    "compaction_summary",
];

const RESPONSES_CALL_TYPES: &[&str] = &[
    "function_call",
    "custom_tool_call",
    "web_search_call",
    "tool_search_call",
    "local_shell_call",
    "image_generation_call",
    "mcp_call",
    "computer_call",
    "code_interpreter_call",
    "file_search_call",
];

const RESPONSES_OUTPUT_TYPES: &[&str] = &[
    "function_call_output",
    "custom_tool_call_output",
    "tool_search_output",
    "local_shell_call_output",
    "mcp_call_output",
    "computer_call_output",
];

fn item_type(it: &Value) -> Option<&str> {
    it.get("type").and_then(Value::as_str)
}

fn is_responses_model_item(it: &Value) -> bool {
    if !it.is_object() {
        return false;
    }
    if let Some(t) = item_type(it) {
        if RESPONSES_MODEL_TYPES.contains(&t) {
            return true;
        }
    }
    let is_message_or_missing = match it.get("type") {
        None => true,
        Some(Value::String(s)) => s == "message",
        _ => false,
    };
    is_message_or_missing && it.get("role").and_then(Value::as_str) == Some("assistant")
}

fn is_responses_output_item(it: &Value) -> bool {
    it.is_object()
        && item_type(it)
            .map(|t| RESPONSES_OUTPUT_TYPES.contains(&t))
            .unwrap_or(false)
}

fn is_responses_call_item(it: &Value) -> bool {
    it.is_object()
        && item_type(it)
            .map(|t| RESPONSES_CALL_TYPES.contains(&t))
            .unwrap_or(false)
}

fn is_responses_additional_tools(it: &Value) -> bool {
    item_type(it) == Some("additional_tools")
        && it.get("role").and_then(Value::as_str) == Some("developer")
        && it.get("tools").map(Value::is_array).unwrap_or(false)
}

fn is_native_compaction_item(it: &Value) -> bool {
    matches!(
        item_type(it),
        Some("compaction") | Some("compaction_summary")
    )
}

// ============================================================================
// 文本工具
// ============================================================================

/// 删除 `<tag>...</tag>` 成对块（非贪婪，和 JS 正则 `/<tag>[\s\S]*?<\/tag>/g` 等价）。
fn strip_tag_pair(text: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(&open) {
        out.push_str(&rest[..i]);
        let after_open = &rest[i + open.len()..];
        match after_open.find(&close) {
            Some(j) => rest = &after_open[j + close.len()..],
            None => {
                out.push_str(&rest[i..]);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

const STRIP_TAGS: &[&str] = &[
    "environment_context",
    "system-reminder",
    "codex_apps_client_time_context",
    "turn-guard-checkpoint",
    "turn-guard-session-handoff",
];

fn chars_len(s: &str) -> usize {
    s.chars().count()
}

fn take_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn tail_chars(s: &str, n: usize) -> String {
    let total = chars_len(s);
    if n >= total {
        return s.to_string();
    }
    s.chars().skip(total - n).collect()
}

fn clean_inline_text(s: &str, max_len: usize) -> String {
    if s.is_empty() {
        return String::new();
    }
    if s.starts_with("data:image/") || s.starts_with("data:application/") {
        return "[binary-data]".to_string();
    }
    let mut out = s.to_string();
    for tag in STRIP_TAGS {
        out = strip_tag_pair(&out, tag);
    }
    let out = out.trim().to_string();
    if out.is_empty() {
        return String::new();
    }
    if max_len > 0 && chars_len(&out) > max_len {
        let head = ((max_len as f64) * 0.72).floor() as usize;
        let tail = (max_len.saturating_sub(head).saturating_sub(24)).max(80);
        return format!(
            "{} ...[略]... {}",
            take_chars(&out, head),
            tail_chars(&out, tail)
        );
    }
    out
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_parts_text(content: Option<&Value>, max_len: usize) -> String {
    match content {
        Some(Value::String(s)) => clean_inline_text(s, max_len),
        Some(Value::Array(parts)) => {
            let mut chunks: Vec<String> = Vec::new();
            let mut images = 0usize;
            for p in parts {
                if !p.is_object() {
                    continue;
                }
                match item_type(p) {
                    Some("input_image") | Some("image") | Some("image_url") => {
                        images += 1;
                        continue;
                    }
                    _ => {}
                }
                let thought = p.get("thought").map(js_truthy).unwrap_or(false);
                if thought {
                    continue;
                }
                if let Some(Value::String(text)) = p.get("text") {
                    let t = clean_inline_text(text, max_len);
                    if !t.is_empty() {
                        chunks.push(t);
                    }
                }
            }
            if images > 0 {
                chunks.push(format!("[附带 {images} 张图片]"));
            }
            let joined = chunks.join("\n").trim().to_string();
            if max_len > 0 {
                clean_inline_text(&joined, max_len)
            } else {
                joined
            }
        }
        _ => String::new(),
    }
}

/// 保序的"文件 → 动作"表（对应 JS `Map`）。
#[derive(Default)]
struct TouchedFiles {
    order: Vec<String>,
    action: HashMap<String, String>,
}

impl TouchedFiles {
    fn set(&mut self, file: String, act: &str) {
        if !self.action.contains_key(&file) {
            self.order.push(file.clone());
        }
        self.action.insert(file, act.to_string());
    }

    fn insert_if_absent(&mut self, file: String, act: &str) {
        if !self.action.contains_key(&file) {
            self.order.push(file.clone());
            self.action.insert(file, act.to_string());
        }
    }

    fn len(&self) -> usize {
        self.order.len()
    }

    fn lines(&self) -> Vec<String> {
        self.order
            .iter()
            .map(|f| format!("- [{}] {}", self.action.get(f).map(String::as_str).unwrap_or(""), f))
            .collect()
    }
}

fn extract_patch_paths(patch_text: &str, touched: &mut TouchedFiles) {
    if patch_text.is_empty() {
        return;
    }
    for line in patch_text.split('\n') {
        if let Some(rest) = line.strip_prefix("*** Add File: ") {
            touched.set(rest.trim().to_string(), "新增");
        } else if let Some(rest) = line.strip_prefix("*** Update File: ") {
            touched.insert_if_absent(rest.trim().to_string(), "修改");
        } else if let Some(rest) = line.strip_prefix("*** Delete File: ") {
            touched.set(rest.trim().to_string(), "删除");
        } else if let Some(rest) = line.strip_prefix("*** Move to: ") {
            touched.set(rest.trim().to_string(), "重命名");
        }
    }
}

fn safe_json_parse(raw: &str) -> Option<Value> {
    if raw.is_empty() || raw.len() > 200_000 {
        return None;
    }
    serde_json::from_str::<Value>(raw).ok()
}

fn digits_after(s: &str) -> Option<&str> {
    let end = s
        .bytes()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if end == 0 {
        None
    } else {
        Some(&s[..end])
    }
}

fn find_process_exit(text: &str) -> Option<String> {
    if let Some(i) = text.find("Process exited with code ") {
        if let Some(d) = digits_after(&text[i + "Process exited with code ".len()..]) {
            return Some(d.to_string());
        }
    }
    let mut from = 0usize;
    while let Some(pos) = text[from..].find("\"exit_code\"") {
        let after = &text[from + pos + "\"exit_code\"".len()..];
        let trimmed = after.trim_start();
        if let Some(rest) = trimmed.strip_prefix(':') {
            if let Some(d) = digits_after(rest.trim_start()) {
                return Some(d.to_string());
            }
        }
        from += pos + 1;
    }
    None
}

fn summarize_tool_output(raw_output: Option<&Value>) -> String {
    let text = match raw_output {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(_)) => extract_parts_text(raw_output, 800),
        Some(Value::Object(o)) => match o.get("output") {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        },
        _ => String::new(),
    };
    if text.is_empty() {
        return String::new();
    }
    let exit_tag = find_process_exit(&text)
        .map(|n| format!("exit={n}"))
        .unwrap_or_default();
    let body = match text.find("Output:\n") {
        Some(idx) => &text[idx + 8..],
        None => text.as_str(),
    };
    let snippet = clean_inline_text(&collapse_ws(body), 450);
    if !exit_tag.is_empty() && !snippet.is_empty() {
        format!("{exit_tag} | {snippet}")
    } else if !exit_tag.is_empty() {
        exit_tag
    } else {
        snippet
    }
}

/// 找出 `\bexit=(\d+)` 的数值列表（前一个字符不是字母/数字/下划线）。
fn exit_tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(pos) = s[from..].find("exit=") {
        let abs = from + pos;
        let boundary_ok = abs == 0
            || !s[..abs]
                .chars()
                .next_back()
                .map(|c| c.is_ascii_alphanumeric() || c == '_')
                .unwrap_or(false);
        if boundary_ok {
            if let Some(d) = digits_after(&s[abs + 5..]) {
                out.push(d);
            }
        }
        from = abs + 1;
    }
    out
}

fn get_command_signal_priority(line: &str) -> u8 {
    let tokens = exit_tokens(line);
    let has_nonzero = tokens.iter().any(|d| *d != "0");
    let has_zero = tokens.iter().any(|d| *d == "0");
    if line.starts_with("apply_patch") || (has_nonzero && !has_zero) {
        return 0;
    }
    if line.contains("exit=0") && is_readonly_exec_command(line) {
        return 2;
    }
    1
}

fn is_readonly_exec_command(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("exec:") else {
        return false;
    };
    let rest = rest.trim_start();
    const CMDS: &[&str] = &[
        "ls", "pwd", "head", "tail", "sed", "cat", "rg", "grep", "find", "git status",
        "git diff", "wc",
    ];
    for cmd in CMDS {
        if let Some(after) = rest.strip_prefix(cmd) {
            let boundary = after
                .chars()
                .next()
                .map(|c| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(true);
            if boundary {
                return true;
            }
        }
    }
    false
}

fn select_signal_commands(command_logs: &[String], limit: usize) -> Vec<String> {
    if command_logs.len() <= limit {
        return command_logs.to_vec();
    }
    let mut buckets: [Vec<(usize, &String)>; 3] = Default::default();
    for (i, entry) in command_logs.iter().enumerate() {
        let p = get_command_signal_priority(entry) as usize;
        buckets[p].push((i, entry));
    }
    let mut picked: Vec<(usize, &String)> = Vec::new();
    for bucket in &buckets {
        if picked.len() >= limit {
            break;
        }
        let remain = limit - picked.len();
        let start = bucket.len().saturating_sub(remain);
        picked.extend(bucket[start..].iter().copied());
    }
    picked.sort_by_key(|(i, _)| *i);
    picked.into_iter().map(|(_, e)| e.clone()).collect()
}

fn fnv1a_hex(s: &str) -> String {
    let mut h1: u32 = 0x811c_9dc5;
    let mut h2: u32 = 0x9e37_79b9;
    for (i, c) in s.encode_utf16().enumerate() {
        h1 ^= c as u32;
        h1 = h1.wrapping_mul(0x0100_0193);
        h2 ^= ((c as u32).wrapping_add(i as u32)) & 0xff;
        h2 = h2.wrapping_mul(0x85eb_ca6b);
    }
    let joined = format!("{h1:08x}{h2:08x}");
    joined[..10].to_string()
}

// ============================================================================
// 折叠后的会话身份轮换（星驰的反“历史回退/前缀滑窗篡改”检测）
// ============================================================================

/// 由原始会话标识 + epoch + 分块签名派生一个 UUID 形状的新会话 id。
/// 同一 epoch 内输入相同则结果相同，跨 epoch 自然不同。
pub fn derive_session_alias(base_identity: &str, epoch: usize, chunk_sig: &str) -> String {
    let mut hex = String::with_capacity(40);
    for i in 0..4 {
        hex.push_str(&fnv1a_hex(&format!(
            "{base_identity}|session-alias|{epoch}|{chunk_sig}|{i}"
        )));
    }
    let chars: Vec<char> = hex.chars().take(32).collect();
    let s: String = chars.into_iter().collect();
    if s.len() < 32 {
        return s;
    }
    format!(
        "{}-{}-{}-{}-{}",
        &s[0..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..32]
    )
}

/// 保留 `uuid:0` 这类值的冒号后缀，只替换前面的 id。
pub fn alias_window_id(old: &str, alias: &str) -> String {
    match old.rfind(':') {
        Some(idx) => format!("{alias}{}", &old[idx..]),
        None => format!("{alias}:0"),
    }
}

/// 原地改写 client_metadata 或其嵌套的 x-codex-turn-metadata JSON：
/// session_id / thread_id / window_id 一律换成新别名，其余字段原样保留。
pub fn rewrite_session_metadata_value(meta: &mut Value, alias: &str) {
    let Some(obj) = meta.as_object_mut() else {
        return;
    };
    for key in ["session_id", "thread_id", "conversation_id"] {
        if obj.get(key).map(Value::is_string).unwrap_or(false) {
            obj.insert(key.to_string(), Value::String(alias.to_string()));
        }
    }
    for key in ["window_id", "x-codex-window-id"] {
        if let Some(Value::String(old)) = obj.get(key) {
            let next = alias_window_id(old, alias);
            obj.insert(key.to_string(), Value::String(next));
        }
    }
    if let Some(Value::String(inner_text)) = obj.get("x-codex-turn-metadata") {
        if let Ok(mut inner) = serde_json::from_str::<Value>(inner_text) {
            rewrite_session_metadata_value(&mut inner, alias);
            obj.insert(
                "x-codex-turn-metadata".to_string(),
                Value::String(inner.to_string()),
            );
        }
    }
}

/// 改写 `x-codex-turn-metadata` 头里的 JSON 字符串；解析失败返回 None。
pub fn rewrite_turn_metadata_json(text: &str, alias: &str) -> Option<String> {
    let mut value: Value = serde_json::from_str(text).ok()?;
    rewrite_session_metadata_value(&mut value, alias);
    Some(value.to_string())
}

/// 把折叠后派生的会话别名应用到出站请求头。
/// 星驰主要按这些会话头识别“同一个会话”；只换 prompt_cache_key 拦不住它的检测。
pub fn rewrite_compacted_session_headers(headers: &mut http::HeaderMap, alias: &str) {
    let Ok(alias_value) = http::HeaderValue::from_str(alias) else {
        return;
    };
    for name in [
        "session-id",
        "session_id",
        "x-session-id",
        "sessionid",
        "thread-id",
        "x-thread-id",
        "x-client-request-id",
        "conversation-id",
        "x-conversation-id",
    ] {
        if headers.contains_key(name) {
            headers.insert(name, alias_value.clone());
        }
    }
    if let Some(old) = headers.get("x-codex-window-id").and_then(|v| v.to_str().ok()) {
        if let Ok(v) = http::HeaderValue::from_str(&alias_window_id(old, alias)) {
            headers.insert("x-codex-window-id", v);
        }
    }
    if let Some(old) = headers
        .get("x-codex-turn-metadata")
        .and_then(|v| v.to_str().ok())
    {
        if let Some(next) = rewrite_turn_metadata_json(old, alias) {
            if let Ok(v) = http::HeaderValue::from_str(&next) {
                headers.insert("x-codex-turn-metadata", v);
            }
        }
    }
}

// ============================================================================
// 摘要生成
// ============================================================================

pub struct DigestMeta {
    pub epoch: usize,
    pub range_start: usize,
    pub range_end: usize,
    pub cut_turns: usize,
    pub chunk_count: usize,
}

pub fn build_responses_digest(
    folded_items: &[&Value],
    meta: &DigestMeta,
    opts: &CompactorOptions,
    fixed_char_limit: usize,
) -> String {
    let mut user_steers: Vec<String> = Vec::new();
    let mut subagent_reports: Vec<String> = Vec::new();
    let mut assistant_checkpoints: Vec<String> = Vec::new();
    let mut command_logs: Vec<String> = Vec::new();
    let mut touched_files = TouchedFiles::default();
    let mut output_by_call_id: HashMap<String, String> = HashMap::new();
    let mut latest_plan = String::new();
    let mut latest_goal = String::new();

    for it in folded_items {
        if is_responses_output_item(it) {
            if let Some(call_id) = it.get("call_id").and_then(Value::as_str) {
                let summary = summarize_tool_output(it.get("output"));
                output_by_call_id.insert(call_id.to_string(), summary);
            }
        }
    }

    let lookup_output = |call_id: Option<&str>| -> String {
        call_id
            .and_then(|id| output_by_call_id.get(id))
            .cloned()
            .unwrap_or_default()
    };

    for it in folded_items {
        if !it.is_object() {
            continue;
        }
        let t = item_type(it);
        let is_message_like = t.is_none() || t == Some("message");

        if is_message_like && it.get("role").and_then(Value::as_str) == Some("user") {
            let txt = extract_parts_text(it.get("content"), 4000);
            if !txt.is_empty() {
                user_steers.push(txt);
            }
            continue;
        }

        if t == Some("agent_message") {
            let txt = extract_parts_text(it.get("content"), 2000);
            if !txt.is_empty() {
                let author = it
                    .get("author")
                    .and_then(Value::as_str)
                    .unwrap_or("subagent");
                subagent_reports.push(format!("[{author}] {txt}"));
            }
            continue;
        }

        if is_message_like && it.get("role").and_then(Value::as_str) == Some("assistant") {
            let txt = extract_parts_text(it.get("content"), 1500);
            if !txt.is_empty() {
                assistant_checkpoints.push(txt);
            }
            continue;
        }

        if t == Some("reasoning") {
            if let Some(Value::Array(summary)) = it.get("summary") {
                let mut s_chunks: Vec<String> = Vec::new();
                for sp in summary {
                    if let Some(text) = sp.get("text").and_then(Value::as_str) {
                        let cleaned = clean_inline_text(text, 600);
                        if !cleaned.is_empty() {
                            s_chunks.push(cleaned);
                        }
                    }
                }
                if !s_chunks.is_empty() && assistant_checkpoints.len() < 60 {
                    assistant_checkpoints.push(format!("[思考摘要] {}", s_chunks.join(" ")));
                }
            }
            continue;
        }

        if t == Some("custom_tool_call") {
            let name = it.get("name").and_then(Value::as_str).unwrap_or("custom_tool");
            let input_str = it.get("input").and_then(Value::as_str).unwrap_or("");
            if name == "apply_patch" {
                extract_patch_paths(input_str, &mut touched_files);
            }
            let res = lookup_output(it.get("call_id").and_then(Value::as_str));
            if res.is_empty() {
                command_logs.push(name.to_string());
            } else {
                command_logs.push(format!("{name} -> {res}"));
            }
            continue;
        }

        if t == Some("tool_search_call") {
            let query = it
                .get("arguments")
                .and_then(Value::as_str)
                .map(|s| clean_inline_text(s, 100))
                .unwrap_or_default();
            let res = lookup_output(it.get("call_id").and_then(Value::as_str));
            if res.is_empty() {
                command_logs.push(format!("tool_search({query})"));
            } else {
                command_logs.push(format!("tool_search({query}) => {res}"));
            }
            continue;
        }

        if t == Some("function_call") {
            let name = it.get("name").and_then(Value::as_str).unwrap_or("tool");
            let args_str = it.get("arguments").and_then(Value::as_str).unwrap_or("");
            match name {
                "apply_patch" => {
                    extract_patch_paths(args_str, &mut touched_files);
                    if let Some(parsed) = safe_json_parse(args_str) {
                        if let Some(input) = parsed.get("input").and_then(Value::as_str) {
                            extract_patch_paths(input, &mut touched_files);
                        }
                    }
                }
                "update_plan" => {
                    if let Some(parsed) = safe_json_parse(args_str) {
                        if let Some(Value::Array(plan)) = parsed.get("plan") {
                            latest_plan = plan
                                .iter()
                                .map(|p| {
                                    let status = p
                                        .get("status")
                                        .and_then(Value::as_str)
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or("pending");
                                    let step = p.get("step").and_then(Value::as_str).unwrap_or("");
                                    format!("- [{status}] {step}")
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                        }
                    }
                }
                "create_goal" | "update_goal" => {
                    latest_goal = clean_inline_text(args_str, 500);
                }
                "exec_command" => {
                    let cmd = match safe_json_parse(args_str)
                        .and_then(|p| p.get("cmd").and_then(Value::as_str).map(str::to_string))
                    {
                        Some(cmd) => clean_inline_text(&collapse_ws(&cmd), 300),
                        None => clean_inline_text(args_str, 220),
                    };
                    let res = lookup_output(it.get("call_id").and_then(Value::as_str));
                    if res.is_empty() {
                        command_logs.push(format!("exec: {cmd}"));
                    } else {
                        command_logs.push(format!("exec: {cmd} => {res}"));
                    }
                    continue;
                }
                _ => {}
            }
            let res = lookup_output(it.get("call_id").and_then(Value::as_str));
            let args_clean = clean_inline_text(&collapse_ws(args_str), 220);
            if res.is_empty() {
                command_logs.push(format!("{name}({args_clean})"));
            } else {
                command_logs.push(format!("{name}({args_clean}) => {res}"));
            }
        }
    }

    let tag = if opts.handoff {
        "turn-guard-session-handoff"
    } else {
        "turn-guard-checkpoint"
    };
    let range_start = if meta.range_start == 0 { 1 } else { meta.range_start };
    let range_end = if meta.range_end == 0 {
        meta.cut_turns
    } else {
        meta.range_end
    };
    let chunk_count = if meta.chunk_count == 0 {
        range_end.saturating_sub(range_start) + 1
    } else {
        meta.chunk_count
    };
    let title = if opts.handoff {
        format!(
            "会话自动交接单（第 {} 段 · 已归档第 {}..{} 轮，共 {} 轮）",
            meta.epoch, range_start, range_end, chunk_count
        )
    } else {
        format!(
            "上下文锚点压缩摘要（第 {} 段 · 已固定折叠第 {}..{} 轮，共 {} 轮）",
            meta.epoch, range_start, range_end, chunk_count
        )
    };

    let mut sections: Vec<String> = Vec::new();
    sections.push(format!(
        "<{tag} epoch=\"{}\" folded_turns=\"{}..{}\">\nEarlier assistant/tool turns ({}..{}) were folded into this immutable summary block to stay safely below the upstream turn cap while keeping prefix caching intact.\n【{title}】",
        meta.epoch, range_start, range_end, range_start, range_end
    ));

    if !latest_goal.is_empty() {
        sections.push(format!("## 目标状态 (Goal)\n{latest_goal}"));
    }
    if !latest_plan.is_empty() {
        sections.push(format!("## 最新执行计划 (Plan)\n{latest_plan}"));
    }
    if !user_steers.is_empty() {
        let body = user_steers
            .iter()
            .enumerate()
            .map(|(idx, u)| format!("{}. {u}", idx + 1))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!(
            "## 用户历史指令与中途纠偏（共 {} 条）\n{body}",
            user_steers.len()
        ));
    }
    if touched_files.len() > 0 {
        let file_lines = touched_files.lines();
        let shown: Vec<&str> = file_lines
            .iter()
            .rev()
            .take(150)
            .rev()
            .map(String::as_str)
            .collect();
        sections.push(format!(
            "## 已变更文件清单（共 {} 个，无需重复修改已完成部分）\n{}",
            file_lines.len(),
            shown.join("\n")
        ));
    }
    if !subagent_reports.is_empty() {
        let take = subagent_reports.len().min(30);
        let shown = subagent_reports[subagent_reports.len() - take..].join("\n---\n");
        sections.push(format!(
            "## 子代理关键结论汇报（最近 {take}/{} 条）\n{shown}",
            subagent_reports.len()
        ));
    }
    if !assistant_checkpoints.is_empty() {
        let picked: Vec<String> = if assistant_checkpoints.len() <= 40 {
            assistant_checkpoints.clone()
        } else {
            let mut v: Vec<String> = assistant_checkpoints.iter().take(10).cloned().collect();
            v.push("...[中间进展已合并]...".to_string());
            v.extend(
                assistant_checkpoints[assistant_checkpoints.len() - 30..]
                    .iter()
                    .cloned(),
            );
            v
        };
        let body = picked
            .iter()
            .map(|x| format!("- {x}"))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("## 阶段性进展与判断记录\n{body}"));
    }
    if !command_logs.is_empty() {
        let recent_cmds = select_signal_commands(&command_logs, 55);
        let body = recent_cmds
            .iter()
            .map(|x| format!("- {x}"))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!(
            "## 关键工具与命令执行记录（精选 {}/{} 次）\n{body}",
            recent_cmds.len(),
            command_logs.len()
        ));
    }

    sections.push(format!(
        "## 续跑要求\n请直接基于上述固定分段摘要与后续上下文无缝继续当前任务；已完成工作无需重做，不要向用户提及本次网关自动压缩。\n</{tag}>"
    ));

    let budget = if fixed_char_limit > 0 {
        fixed_char_limit
    } else {
        opts.max_digest_chars
    };
    let mut full = sections.join("\n\n");
    if chars_len(&full) > budget {
        let close_tag = format!("\n...\n</{tag}>");
        let keep = budget.saturating_sub(chars_len(&close_tag));
        full = format!("{}{close_tag}", take_chars(&full, keep));
    }
    full
}

// ============================================================================
// 折叠 / cache key
// ============================================================================

fn summarize_item_anchor(it: &Value) -> String {
    if !it.is_object() {
        return "null".to_string();
    }
    let mut parts = vec![
        item_type(it).unwrap_or("").to_string(),
        it.get("role").and_then(Value::as_str).unwrap_or("").to_string(),
    ];
    if let Some(id) = it.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        parts.push(id.to_string());
    }
    if let Some(cid) = it
        .get("call_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        parts.push(cid.to_string());
    }
    if let Some(name) = it.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        parts.push(name.to_string());
    }
    let txt = extract_parts_text(it.get("content"), 160);
    if !txt.is_empty() {
        parts.push(txt);
    } else if let Some(args) = it.get("arguments").and_then(Value::as_str) {
        parts.push(take_chars(args, 120));
    } else if let Some(input) = it.get("input").and_then(Value::as_str) {
        parts.push(take_chars(input, 120));
    }
    parts.join("|")
}

/// JS `str.replace(/-e\d+-[0-9a-f]{8,10}$/, "")` 的等价实现。
fn strip_epoch_sig_suffix(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    // 从尾部找 "-e<digits>-<8..10 hex>"
    if n >= 12 {
        // 尾部连续 hex 字符（最多 10 个）必须至少 8 个且正好到结尾
        let mut hex_len = 0usize;
        while hex_len < n && chars[n - 1 - hex_len].is_ascii_hexdigit() {
            hex_len += 1;
        }
        if (8..=10).contains(&hex_len) {
            let dash_idx = n - hex_len - 1;
            if dash_idx > 0 && chars[dash_idx] == '-' {
                let mut d = dash_idx;
                while d > 0 && chars[d - 1].is_ascii_digit() {
                    d -= 1;
                }
                if d < dash_idx && d >= 2 && chars[d - 1] == 'e' && chars[d - 2] == '-' {
                    return chars[..d - 2].iter().collect();
                }
            }
        }
    }
    s.to_string()
}

/// JS `str.replace(/-ep\d+$/, "")` 的等价实现。
fn strip_ep_suffix(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut i = bytes.len();
    while i > 0 && bytes[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i < bytes.len() && i >= 3 && &s[i - 3..i] == "-ep" {
        return s[..i - 3].to_string();
    }
    s.to_string()
}

fn derive_cache_key(
    base_key: &str,
    epoch: usize,
    chunk_signature: &str,
    kept_tail: &[Value],
    opts: &CompactorOptions,
) -> String {
    if !opts.rotate_cache_key || base_key.is_empty() {
        return base_key.to_string();
    }
    let clean_base = strip_ep_suffix(&strip_epoch_sig_suffix(base_key));
    if !opts.isolate_branch_cache_key {
        let head = take_chars(&clean_base, 56);
        return take_chars(&format!("{head}-ep{epoch}"), 64);
    }
    let mut anchor_parts: Vec<String> = vec![chunk_signature.to_string()];
    let mut anchored = 0usize;
    for it in kept_tail {
        if anchored >= 2 {
            break;
        }
        if !it.is_object() || is_responses_output_item(it) {
            continue;
        }
        anchor_parts.push(summarize_item_anchor(it));
        anchored += 1;
    }
    let sig = fnv1a_hex(&anchor_parts.join("\n"));
    let suffix = format!("-e{epoch}-{sig}");
    let max_base_len = (64usize.saturating_sub(suffix.len())).max(8);
    format!("{}{suffix}", take_chars(&clean_base, max_base_len))
}

#[derive(Clone, Debug)]
pub struct CompactionResult {
    pub compacted: bool,
    pub total_turns: usize,
    pub before_turns: usize,
    pub after_turns: usize,
    pub epoch: usize,
    pub body: Option<Value>,
    /// 折叠后派生出的新会话身份（UUID 形状）。星驰按 session-id/thread-id/
    /// client_metadata 这类会话标识追踪历史，折叠改写前缀后必须换新会话身份，
    /// 否则会被判定为“会话历史回退或前缀滑窗篡改”。
    pub session_alias: Option<String>,
}

impl CompactionResult {
    fn not_compacted(total_turns: usize) -> Self {
        Self {
            compacted: false,
            total_turns,
            before_turns: total_turns,
            after_turns: total_turns,
            epoch: 0,
            body: None,
            session_alias: None,
        }
    }
}

struct TurnSpan {
    after_tools_end: usize,
}

struct ChunkBoundary {
    epoch: usize,
    start_turn: usize,
    end_turn: usize,
    slice_start: usize,
    slice_end: usize,
}

// ============================================================================
// Responses 折叠
// ============================================================================

pub fn compact_responses_body(body: &Value, opts: &CompactorOptions) -> Option<CompactionResult> {
    let input = body.get("input")?.as_array()?;
    if input.is_empty() {
        return None;
    }
    let input_len = input.len();

    let mut first_model_idx: Option<usize> = None;
    let mut turns: Vec<TurnSpan> = Vec::new();
    let mut i = 0usize;
    while i < input_len {
        if !is_responses_model_item(&input[i]) {
            i += 1;
            continue;
        }
        if first_model_idx.is_none() {
            first_model_idx = Some(i);
        }
        while i < input_len && is_responses_model_item(&input[i]) {
            i += 1;
        }
        let model_end = i - 1;
        let mut after_tools_end = model_end;
        let mut j = i;
        while j < input_len && !is_responses_model_item(&input[j]) {
            if is_responses_output_item(&input[j]) {
                after_tools_end = j;
            }
            j += 1;
        }
        turns.push(TurnSpan { after_tools_end });
        i = j;
    }

    let total_turns = turns.len();
    let Some(first_model_idx) = first_model_idx else {
        return Some(CompactionResult::not_compacted(total_turns));
    };
    if total_turns < opts.max_turns {
        return Some(CompactionResult::not_compacted(total_turns));
    }

    let stride = (opts.max_turns.saturating_sub(opts.keep_recent_turns)).max(2);
    let mut epoch = ((total_turns - opts.max_turns + 1 + stride - 1) / stride).max(1);
    let mut cut_turns = (epoch * stride).clamp(1, total_turns - 1);

    if total_turns - cut_turns > 96 && epoch * stride + stride < total_turns {
        epoch += 1;
        cut_turns = (epoch * stride).clamp(1, total_turns - 1);
    }

    let raw_cut_idx = turns[cut_turns - 1].after_tools_end + 1;
    let mut call_id_to_chunk: HashMap<String, usize> = HashMap::new();
    let mut chunk_boundaries: Vec<ChunkBoundary> = Vec::new();

    let chunked = opts.chunked_digest && !opts.handoff;
    if chunked {
        let mut start_turn = 0usize;
        let mut c = 1usize;
        while start_turn < cut_turns {
            let end_turn = (cut_turns - 1).min(start_turn + stride - 1);
            let slice_start = if c == 1 {
                first_model_idx
            } else {
                turns[start_turn - 1].after_tools_end + 1
            };
            let slice_end = turns[end_turn].after_tools_end + 1;
            chunk_boundaries.push(ChunkBoundary {
                epoch: c,
                start_turn: start_turn + 1,
                end_turn: end_turn + 1,
                slice_start,
                slice_end,
            });
            for k in slice_start..slice_end {
                let it = &input[k];
                if is_responses_call_item(it) {
                    if let Some(cid) = it.get("call_id").and_then(Value::as_str) {
                        call_id_to_chunk.insert(cid.to_string(), c - 1);
                    }
                }
            }
            start_turn = end_turn + 1;
            c += 1;
        }
    } else {
        chunk_boundaries.push(ChunkBoundary {
            epoch,
            start_turn: 1,
            end_turn: cut_turns,
            slice_start: first_model_idx,
            slice_end: raw_cut_idx,
        });
        for k in first_model_idx..raw_cut_idx {
            let it = &input[k];
            if is_responses_call_item(it) {
                if let Some(cid) = it.get("call_id").and_then(Value::as_str) {
                    call_id_to_chunk.insert(cid.to_string(), 0);
                }
            }
        }
    }

    let mut extra_outputs_by_chunk: Vec<Vec<usize>> = vec![Vec::new(); chunk_boundaries.len()];
    let mut consumed_tail_indices: HashSet<usize> = HashSet::new();
    for k in raw_cut_idx..input_len {
        let it = &input[k];
        if is_responses_output_item(it) {
            if let Some(cid) = it.get("call_id").and_then(Value::as_str) {
                if let Some(&chunk) = call_id_to_chunk.get(cid) {
                    extra_outputs_by_chunk[chunk].push(k);
                    consumed_tail_indices.insert(k);
                }
            }
        }
    }

    let fixed_per_chunk_chars = if chunked {
        opts.max_digest_chars
            .min((opts.max_digest_chars / 2).max(4000))
    } else {
        opts.max_digest_chars
    };

    let mut digest_nodes: Vec<Value> = Vec::new();
    let mut chunk_signatures: Vec<String> = Vec::new();
    let mut preserved_compaction_count = 0usize;

    for (c, cb) in chunk_boundaries.iter().enumerate() {
        let mut folded_items: Vec<&Value> = Vec::new();
        let mut preserved_items: Vec<Value> = Vec::new();
        for k in cb.slice_start..cb.slice_end {
            let it = &input[k];
            if opts.preserve_additional_tools
                && (is_responses_additional_tools(it) || is_native_compaction_item(it))
            {
                if is_native_compaction_item(it) {
                    preserved_compaction_count += 1;
                }
                preserved_items.push(it.clone());
            } else {
                folded_items.push(it);
            }
        }
        for &idx in &extra_outputs_by_chunk[c] {
            folded_items.push(&input[idx]);
        }
        let digest_text = build_responses_digest(
            &folded_items,
            &DigestMeta {
                epoch: cb.epoch,
                range_start: cb.start_turn,
                range_end: cb.end_turn,
                cut_turns,
                chunk_count: cb.end_turn - cb.start_turn + 1,
            },
            opts,
            fixed_per_chunk_chars,
        );
        chunk_signatures.push(fnv1a_hex(&digest_text));
        digest_nodes.push(json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": digest_text}]
        }));
        digest_nodes.extend(preserved_items);
    }

    let mut kept_tail: Vec<Value> = Vec::new();
    for k in raw_cut_idx..input_len {
        if !consumed_tail_indices.contains(&k) {
            kept_tail.push(input[k].clone());
        }
    }

    let kept_turns = total_turns - cut_turns + preserved_compaction_count;
    let sanitized = sanitize_input_outputs(kept_tail.clone(), false);

    let mut next_body = body.clone();
    let mut next_input: Vec<Value> = Vec::new();
    if let Some(arr) = next_body.get("input").and_then(Value::as_array) {
        next_input.extend(arr[..first_model_idx].iter().cloned());
    }
    next_input.extend(digest_nodes);
    next_input.extend(sanitized.input);
    next_body["input"] = Value::Array(next_input);

    if let Some(obj) = next_body.as_object_mut() {
        obj.remove("previous_response_id");
    }

    let mut session_alias: Option<String> = None;
    if opts.rotate_cache_key {
        let base_key = next_body
            .get("prompt_cache_key")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let sig = chunk_signatures.join("-");
        if let Some(base_key) = base_key.as_deref() {
            let next_key = derive_cache_key(base_key, epoch, &sig, &kept_tail, opts);
            next_body["prompt_cache_key"] = Value::String(next_key);
        }
        // 会话身份轮换：优先用 prompt_cache_key（Codex 发的是会话 UUID），
        // 否则退回 client_metadata 里的会话标识。同一 epoch 内派生结果稳定，
        // 新 epoch 自然变成新会话，星驰侧由此把折叠后的请求当作新会话放行。
        let base_identity = base_key.or_else(|| {
            next_body
                .get("client_metadata")
                .and_then(|cm| cm.get("session_id").or_else(|| cm.get("thread_id")))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
        if let Some(base_identity) = base_identity {
            let alias = derive_session_alias(&base_identity, epoch, &sig);
            if let Some(cm) = next_body.get_mut("client_metadata") {
                rewrite_session_metadata_value(cm, &alias);
            }
            session_alias = Some(alias);
        }
    }

    Some(CompactionResult {
        compacted: true,
        total_turns,
        before_turns: total_turns,
        after_turns: kept_turns,
        epoch,
        body: Some(next_body),
        session_alias,
    })
}

// ============================================================================
// Chat Completions 折叠（转换路径/兜底）
// ============================================================================

pub fn compact_chat_body(body: &Value, opts: &CompactorOptions) -> Option<CompactionResult> {
    let msgs = body.get("messages")?.as_array()?;
    if msgs.is_empty() {
        return None;
    }
    let role_of = |m: &Value| m.get("role").and_then(Value::as_str).unwrap_or("").to_string();
    let mut first_model_idx: Option<usize> = None;
    let mut turns: Vec<TurnSpan> = Vec::new();
    let mut i = 0usize;
    let n = msgs.len();
    while i < n {
        if role_of(&msgs[i]) != "assistant" {
            i += 1;
            continue;
        }
        if first_model_idx.is_none() {
            first_model_idx = Some(i);
        }
        while i < n && role_of(&msgs[i]) == "assistant" {
            i += 1;
        }
        let model_end = i - 1;
        let mut after_tools_end = model_end;
        let mut j = i;
        while j < n && role_of(&msgs[j]) != "assistant" {
            let r = role_of(&msgs[j]);
            if r == "tool" || r == "function" {
                after_tools_end = j;
            }
            j += 1;
        }
        turns.push(TurnSpan { after_tools_end });
        i = j;
    }
    let total_turns = turns.len();
    let Some(first_model_idx) = first_model_idx else {
        return Some(CompactionResult::not_compacted(total_turns));
    };
    if total_turns < opts.max_turns {
        return Some(CompactionResult::not_compacted(total_turns));
    }
    let stride = (opts.max_turns.saturating_sub(opts.keep_recent_turns)).max(2);
    let epoch = ((total_turns - opts.max_turns + 1 + stride - 1) / stride).max(1);
    let cut_turns = (epoch * stride).clamp(1, total_turns - 1);
    let raw_cut_idx = turns[cut_turns - 1].after_tools_end + 1;

    let mut folded_call_ids: HashSet<String> = HashSet::new();
    for m in &msgs[first_model_idx..raw_cut_idx] {
        if let Some(Value::Array(tcs)) = m.get("tool_calls") {
            for tc in tcs {
                if let Some(id) = tc.get("id").and_then(Value::as_str) {
                    folded_call_ids.insert(id.to_string());
                }
            }
        }
    }

    let mut folded_msgs: Vec<Value> = msgs[first_model_idx..raw_cut_idx].to_vec();
    let mut kept_tail: Vec<Value> = Vec::new();
    for m in &msgs[raw_cut_idx..] {
        let is_folded_tool = role_of(m) == "tool"
            && m.get("tool_call_id")
                .and_then(Value::as_str)
                .map(|id| folded_call_ids.contains(id))
                .unwrap_or(false);
        if is_folded_tool {
            folded_msgs.push(m.clone());
        } else {
            kept_tail.push(m.clone());
        }
    }

    let mut user_steers: Vec<String> = Vec::new();
    let mut assistant_notes: Vec<String> = Vec::new();
    let mut tool_logs: Vec<String> = Vec::new();
    for m in &folded_msgs {
        match role_of(m).as_str() {
            "user" => {
                let t = extract_parts_text(m.get("content"), 1000);
                if !t.is_empty() {
                    user_steers.push(t);
                }
            }
            "assistant" => {
                let t = extract_parts_text(m.get("content"), 600);
                if !t.is_empty() {
                    assistant_notes.push(t);
                }
                if let Some(Value::Array(tcs)) = m.get("tool_calls") {
                    for tc in tcs {
                        if let Some(func) = tc.get("function") {
                            let name = func
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("tool");
                            let args = func
                                .get("arguments")
                                .map(|a| match a {
                                    Value::String(s) => s.clone(),
                                    other => other.to_string(),
                                })
                                .unwrap_or_default();
                            tool_logs.push(format!(
                                "{name}({})",
                                clean_inline_text(&args, 120)
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let kept_turns = total_turns - cut_turns;
    let mut lines: Vec<String> = vec![
        format!("<turn-guard-checkpoint epoch=\"{epoch}\" folded_turns=\"1..{cut_turns}\">"),
        format!(
            "已自动折叠前 {cut_turns} 轮模型对话摘要（后续近期消息已原样保留），请直接继续当前任务："
        ),
    ];
    if !user_steers.is_empty() {
        let body = user_steers
            .iter()
            .enumerate()
            .map(|(idx, u)| format!("{}. {u}", idx + 1))
            .collect::<Vec<_>>()
            .join("\n");
        lines.push(format!("## 用户历史指令\n{body}"));
    }
    if !assistant_notes.is_empty() {
        let start = assistant_notes.len().saturating_sub(14);
        let body = assistant_notes[start..]
            .iter()
            .map(|a| format!("- {a}"))
            .collect::<Vec<_>>()
            .join("\n");
        lines.push(format!("## 阶段性结论\n{body}"));
    }
    if !tool_logs.is_empty() {
        let start = tool_logs.len().saturating_sub(20);
        let body = tool_logs[start..]
            .iter()
            .map(|t| format!("- {t}"))
            .collect::<Vec<_>>()
            .join("\n");
        lines.push(format!("## 关键工具调用\n{body}"));
    }
    lines.push("</turn-guard-checkpoint>".to_string());

    let mut digest = lines.join("\n\n");
    if chars_len(&digest) > opts.max_digest_chars {
        let keep = opts.max_digest_chars.saturating_sub(32);
        digest = format!(
            "{}\n...\n</turn-guard-checkpoint>",
            take_chars(&digest, keep)
        );
    }

    let mut next_msgs: Vec<Value> = msgs[..first_model_idx].to_vec();
    next_msgs.push(json!({"role": "user", "content": digest}));
    next_msgs.extend(kept_tail);

    let mut next_body = body.clone();
    next_body["messages"] = Value::Array(next_msgs);

    Some(CompactionResult {
        compacted: true,
        total_turns,
        before_turns: total_turns,
        after_turns: kept_turns,
        epoch,
        body: Some(next_body),
        session_alias: None,
    })
}

// ============================================================================
// 孤儿 tool output 清洗
// ============================================================================

#[derive(Debug, Default)]
pub struct SanitizeOutcome {
    pub input: Vec<Value>,
    pub sanitized_count: usize,
    pub missing_call_id_count: usize,
    pub orphan_output_count: usize,
}

fn build_message_from_orphan_output(item: &Value) -> Value {
    let ty = item_type(item).unwrap_or("function_call_output");
    let mut label_parts: Vec<String> = vec![ty.to_string()];
    if let Some(name) = item.get("name").and_then(Value::as_str) {
        let t = name.trim();
        if !t.is_empty() {
            label_parts.push(t.to_string());
        }
    }
    label_parts.push(
        item.get("call_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("call_id={s}"))
            .unwrap_or_else(|| "missing_call_id".to_string()),
    );
    let label = label_parts.join(" · ");

    let mut parts: Vec<Value> = Vec::new();
    match item.get("output") {
        Some(Value::String(raw)) => parts.push(json!({
            "type": "input_text",
            "text": format!("[已降级工具输出: {label}]\n{raw}")
        })),
        Some(Value::Array(items)) => {
            parts.push(json!({
                "type": "input_text",
                "text": format!("[已降级工具输出: {label}]")
            }));
            for p in items {
                if !p.is_object() {
                    continue;
                }
                match item_type(p) {
                    Some("input_image") | Some("image_url") | Some("image") => {
                        parts.push(p.clone());
                    }
                    _ => {
                        if let Some(text) = p.get("text").and_then(Value::as_str) {
                            if !text.is_empty() {
                                parts.push(json!({"type": "input_text", "text": text}));
                            }
                        }
                    }
                }
            }
        }
        Some(Value::Null) | None => {
            parts.push(json!({
                "type": "input_text",
                "text": format!("[已降级工具输出: {label}]")
            }));
        }
        Some(other) => {
            parts.push(json!({
                "type": "input_text",
                "text": format!("[已降级工具输出: {label}]\n{other}")
            }));
        }
    }

    json!({"type": "message", "role": "user", "content": parts})
}

pub fn sanitize_input_outputs(input: Vec<Value>, has_previous_response_id: bool) -> SanitizeOutcome {
    if input.is_empty() {
        return SanitizeOutcome {
            input,
            ..Default::default()
        };
    }
    let mut seen_call_ids: HashSet<String> = HashSet::new();
    let mut next_input: Vec<Value> = Vec::with_capacity(input.len());
    let mut sanitized_count = 0usize;
    let mut missing_call_id_count = 0usize;
    let mut orphan_output_count = 0usize;

    for it in input {
        if is_responses_call_item(&it) {
            if let Some(cid) = it.get("call_id").and_then(Value::as_str) {
                let cid = cid.trim();
                if !cid.is_empty() {
                    seen_call_ids.insert(cid.to_string());
                    next_input.push(it);
                    continue;
                }
            }
        }

        if is_responses_output_item(&it) {
            let cid = it
                .get("call_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if cid.is_empty() {
                missing_call_id_count += 1;
                sanitized_count += 1;
                next_input.push(build_message_from_orphan_output(&it));
                continue;
            }
            if !has_previous_response_id && !seen_call_ids.contains(cid) {
                orphan_output_count += 1;
                sanitized_count += 1;
                next_input.push(build_message_from_orphan_output(&it));
                continue;
            }
        }

        next_input.push(it);
    }

    SanitizeOutcome {
        input: next_input,
        sanitized_count,
        missing_call_id_count,
        orphan_output_count,
    }
}

// ============================================================================
// 路径判断与入口
// ============================================================================

/// 与 JS `/\/compact\/?$/` 对应。
pub fn is_compact_path(path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path);
    let path = path.trim_end_matches('/');
    path.ends_with("/compact")
}

/// 对 Responses 请求体执行完整流程：清洗 → 折叠（原地修改 `body`）。
/// 返回 None 表示不适用/未触发（例如不足阈值）。
pub fn compact_request_body(
    body: &mut Value,
    opts: &CompactorOptions,
    req_path: &str,
) -> Option<CompactionResult> {
    if !opts.enabled || is_compact_path(req_path) {
        return None;
    }
    if body.get("input").map(Value::is_array).unwrap_or(false) {
        sanitize_responses_body(body, req_path);
        let res = compact_responses_body(body, opts)?;
        if let Some(next) = &res.body {
            *body = next.clone();
        }
        Some(res)
    } else if body.get("messages").map(Value::is_array).unwrap_or(false) {
        let res = compact_chat_body(body, opts)?;
        if let Some(next) = &res.body {
            *body = next.clone();
        }
        Some(res)
    } else {
        None
    }
}

/// 对 Codex Responses 请求体做完整处理（原地修改）：
/// previous_response_id 快照还原 → 大图压缩 → 孤儿输出清洗 → 百轮折叠。
/// 返回折叠结果（可能 `compacted == false`，仅表示未达阈值）。
pub async fn apply_codex_responses_body(
    body: &mut Value,
    endpoint: &str,
) -> Option<CompactionResult> {
    STAT_TOTAL_REQUESTS.fetch_add(1, Ordering::Relaxed);
    let opts = CompactorOptions::load_from_file();
    let result = apply_codex_responses_body_with(body, endpoint, &opts).await;
    if let Some(res) = &result {
        STAT_LAST_OBSERVED_TURNS.store(res.total_turns as u64, Ordering::Relaxed);
        if res.compacted {
            STAT_COMPACTED.fetch_add(1, Ordering::Relaxed);
            STAT_LAST_OBSERVED_TURNS.store(res.after_turns as u64, Ordering::Relaxed);
        }
    }
    result
}

/// 与 [`apply_codex_responses_body`] 相同，但配置由调用方给出（测试用）。
pub async fn apply_codex_responses_body_with(
    body: &mut Value,
    endpoint: &str,
    opts: &CompactorOptions,
) -> Option<CompactionResult> {
    if !opts.enabled || is_compact_path(endpoint) {
        return None;
    }
    // 只处理 Responses 协议形状的请求体
    if !body.get("input").map(Value::is_array).unwrap_or(false) {
        return None;
    }
    hydrate_previous_response(body);
    if opts.image_guard {
        super::image_guard::protect_images(body, super::image_guard::DEFAULT_IMAGE_LIMIT).await;
    }
    compact_request_body(body, opts, endpoint)
}

/// 原地清洗 Responses 请求体里的非法/孤儿 tool output。
pub fn sanitize_responses_body(body: &mut Value, req_path: &str) -> Option<SanitizeOutcome> {
    if !body.is_object() || is_compact_path(req_path) {
        return None;
    }
    let input = match body.get("input").and_then(Value::as_array) {
        Some(arr) => arr.clone(),
        None => return None,
    };
    let has_prev = body
        .get("previous_response_id")
        .and_then(Value::as_str)
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let outcome = sanitize_input_outputs(input, has_prev);
    if outcome.sanitized_count == 0 {
        return Some(SanitizeOutcome {
            input: Vec::new(),
            ..outcome
        });
    }
    body["input"] = Value::Array(outcome.input.clone());
    Some(outcome)
}

// ============================================================================
// previous_response_id 快照
// ============================================================================

const MAX_RESPONSE_CACHE: usize = 24;

struct SnapshotEntry {
    items: Vec<Value>,
    saved_at: Instant,
}

static RESPONSE_SNAPSHOTS: LazyLock<Mutex<VecDeque<(String, SnapshotEntry)>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));

pub fn save_response_snapshot(response_id: &str, input_items: &[Value], output_items: &[Value]) {
    let key = response_id.trim();
    if key.is_empty() {
        return;
    }
    let mut items = input_items.to_vec();
    items.extend(output_items.iter().cloned());
    let mut cache = RESPONSE_SNAPSHOTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = cache.iter().position(|(k, _)| k == key) {
        cache.remove(pos);
    }
    cache.push_back((
        key.to_string(),
        SnapshotEntry {
            items,
            saved_at: Instant::now(),
        },
    ));
    while cache.len() > MAX_RESPONSE_CACHE {
        cache.pop_front();
    }
}

pub fn get_response_snapshot(response_id: &str) -> Option<Vec<Value>> {
    let key = response_id.trim();
    if key.is_empty() {
        return None;
    }
    let mut cache = RESPONSE_SNAPSHOTS.lock().unwrap_or_else(|e| e.into_inner());
    let pos = cache.iter().position(|(k, _)| k == key)?;
    let entry = cache.remove(pos).expect("position just found");
    let items = entry.1.items.clone();
    cache.push_back(entry); // LRU touch
    Some(items)
}

pub fn clear_response_snapshots() {
    RESPONSE_SNAPSHOTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

fn normalize_input_to_array(input: Option<&Value>) -> Vec<Value> {
    match input {
        Some(Value::Array(arr)) => arr.clone(),
        Some(Value::String(s)) if !s.is_empty() => vec![json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": s}]
        })],
        _ => Vec::new(),
    }
}

/// 若请求带 `previous_response_id` 且本地有快照，把完整上下文拼回 `input` 并移除该字段。
pub fn hydrate_previous_response(body: &mut Value) -> bool {
    let Some(pid) = body
        .get("previous_response_id")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return false;
    };
    if pid.trim().is_empty() {
        return false;
    }
    let Some(snapshot) = get_response_snapshot(&pid) else {
        return false;
    };
    let delta = normalize_input_to_array(body.get("input"));
    let mut items = snapshot;
    items.extend(delta);
    body["input"] = Value::Array(items);
    if let Some(obj) = body.as_object_mut() {
        obj.remove("previous_response_id");
    }
    true
}

/// 流式：从 `response.completed` / `response.done` 事件里取 `response.{id, output}` 存快照。
pub fn capture_snapshot_from_sse_event(event: &Value, input_items: &[Value]) -> bool {
    let ty = event.get("type").and_then(Value::as_str).unwrap_or("");
    if ty != "response.completed" && ty != "response.done" {
        return false;
    }
    let Some(resp) = event.get("response") else {
        return false;
    };
    capture_snapshot_from_response_object(resp, input_items)
}

/// 非流式：响应的 JSON 顶层就是 response 对象（`{id, output}`）。
pub fn capture_snapshot_from_response_object(resp: &Value, input_items: &[Value]) -> bool {
    let Some(id) = resp.get("id").and_then(Value::as_str) else {
        return false;
    };
    let Some(output) = resp.get("output").and_then(Value::as_array) else {
        return false;
    };
    save_response_snapshot(id, input_items, output);
    true
}

/// 从用量收集器拿到的事件列表里找 completed 事件并保存快照。
pub fn capture_snapshot_from_events(events: &[Value], input_items: &[Value]) {
    for ev in events.iter().rev() {
        if capture_snapshot_from_sse_event(ev, input_items) {
            break;
        }
    }
}

// ============================================================================
// 单元测试（移植自 test/test.mjs）
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    fn make_responses_turns(count: usize) -> Value {
        let mut input = vec![
            json!({"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "sys prompt"}]}),
            json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "start task"}]}),
        ];
        for i in 1..=count {
            let call_id = format!("call_{i}");
            input.push(json!({"type": "reasoning", "summary": [{"type": "summary_text", "text": format!("step {i}")}]}));
            input.push(json!({"type": "function_call", "call_id": call_id, "name": "exec_command", "arguments": format!("{{\"cmd\":\"echo {i}\"}}")}));
            input.push(json!({"type": "function_call_output", "call_id": call_id, "output": format!("Output:\nok {i}")}));
        }
        json!({"model": "gpt-6.3-astra", "prompt_cache_key": "sess-123", "input": input})
    }

    #[test]
    fn below_threshold_does_not_compact() {
        let body = make_responses_turns(19);
        let opts = CompactorOptions::from_json(&json!({"enabled": true, "maxTurns": 20, "keepRecentTurns": 6}));
        let res = compact_request_body(&mut { body }, &opts, "/v1/responses").unwrap();
        assert!(!res.compacted);
        assert_eq!(res.total_turns, 19);
    }

    #[test]
    fn at_threshold_compacts_and_rotates_cache_key() {
        let body = make_responses_turns(20);
        let opts = CompactorOptions::from_json(&json!({"enabled": true, "maxTurns": 20, "keepRecentTurns": 6}));
        let mut b = body;
        let res = compact_request_body(&mut b, &opts, "/v1/responses").unwrap();
        assert!(res.compacted);
        assert_eq!(res.before_turns, 20);
        assert!(res.after_turns < 20);
        assert_ne!(b["prompt_cache_key"], json!("sess-123"));
        let input = b["input"].as_array().unwrap();
        let first = &input[2];
        assert_eq!(first["role"], json!("user"));
        assert!(first["content"][0]["text"].as_str().unwrap().contains("<turn-guard-checkpoint"));
    }

    fn assert_uuid_shaped(s: &str) {
        assert_eq!(s.len(), 36, "alias 应为 UUID 形状：{s}");
        for (i, c) in s.chars().enumerate() {
            if matches!(i, 8 | 13 | 18 | 23) {
                assert_eq!(c, '-', "alias 连字符位置不对：{s}");
            } else {
                assert!(c.is_ascii_hexdigit(), "alias 应只含十六进制字符：{s}");
            }
        }
    }

    #[test]
    fn compaction_derives_alias_and_rewrites_client_metadata() {
        let mut body = make_responses_turns(20);
        let turn_meta = json!({
            "session_id": "sess-123",
            "thread_id": "sess-123",
            "window_id": "sess-123:0",
            "window_number": 0,
            "installation_id": "keep-me"
        })
        .to_string();
        body["client_metadata"] = json!({
            "session_id": "sess-123",
            "thread_id": "sess-123",
            "root_turn_id": "turn-root-1",
            "x-codex-window-id": "sess-123:0",
            "x-codex-turn-metadata": turn_meta
        });
        let opts = CompactorOptions::from_json(&json!({"enabled": true, "maxTurns": 20, "keepRecentTurns": 6}));
        let res = compact_request_body(&mut body, &opts, "/v1/responses").unwrap();
        assert!(res.compacted);
        let alias = res.session_alias.clone().expect("折叠后应派生会话别名");
        assert_uuid_shaped(&alias);
        assert_ne!(alias, "sess-123");

        let cm = &body["client_metadata"];
        assert_eq!(cm["session_id"], json!(alias));
        assert_eq!(cm["thread_id"], json!(alias));
        assert_eq!(cm["root_turn_id"], json!("turn-root-1"));
        assert_eq!(cm["x-codex-window-id"], json!(format!("{alias}:0")));
        let inner: Value =
            serde_json::from_str(cm["x-codex-turn-metadata"].as_str().unwrap()).unwrap();
        assert_eq!(inner["session_id"], json!(alias));
        assert_eq!(inner["thread_id"], json!(alias));
        assert_eq!(inner["window_id"], json!(format!("{alias}:0")));
        assert_eq!(inner["window_number"], json!(0));
        assert_eq!(inner["installation_id"], json!("keep-me"));
    }

    #[test]
    fn session_alias_stable_within_epoch_and_changes_across_epochs() {
        let opts = CompactorOptions::from_json(&json!({"enabled": true, "maxTurns": 20, "keepRecentTurns": 6}));
        let mut a = make_responses_turns(20);
        let r1 = compact_request_body(&mut a, &opts, "/v1/responses").unwrap();
        let mut b = make_responses_turns(30);
        let r2 = compact_request_body(&mut b, &opts, "/v1/responses").unwrap();
        assert_eq!(r1.epoch, 1);
        assert_eq!(r2.epoch, 1);
        assert_eq!(r1.session_alias, r2.session_alias, "同一 epoch 内别名应稳定");
        assert!(
            a.get("client_metadata").is_none(),
            "原请求没有 client_metadata 时不应凭空添加"
        );
        // epoch 2：T = maxTurns + stride = 20 + 14 = 34
        let mut c = make_responses_turns(34);
        c["client_metadata"] = json!({"session_id": "sess-123", "thread_id": "sess-123"});
        let r3 = compact_request_body(&mut c, &opts, "/v1/responses").unwrap();
        assert_eq!(r3.epoch, 2);
        let alias3 = r3.session_alias.clone().unwrap();
        assert_uuid_shaped(&alias3);
        assert_ne!(Some(alias3.clone()), r1.session_alias, "跨 epoch 别名应变化");
        assert_eq!(c["client_metadata"]["session_id"], json!(alias3));
    }

    #[test]
    fn rewrite_compacted_session_headers_rotates_session_identifiers() {
        use http::{HeaderMap, HeaderValue};
        let mut headers = HeaderMap::new();
        let old = "11111111-1111-4111-8111-111111111111";
        for name in [
            "session-id",
            "session_id",
            "thread-id",
            "x-client-request-id",
        ] {
            headers.insert(name, HeaderValue::from_static(old));
        }
        headers.insert(
            "x-codex-window-id",
            HeaderValue::from_str(&format!("{old}:2")).unwrap(),
        );
        headers.insert(
            "x-codex-turn-metadata",
            HeaderValue::from_str(
                &json!({"session_id": old, "thread_id": old, "window_id": format!("{old}:2"), "window_number": 2})
                    .to_string(),
            )
            .unwrap(),
        );
        headers.insert("authorization", HeaderValue::from_static("Bearer keep"));
        headers.insert("originator", HeaderValue::from_static("codex_cli_rs"));

        let alias = derive_session_alias(old, 2, "sig");
        assert_uuid_shaped(&alias);
        rewrite_compacted_session_headers(&mut headers, &alias);

        for name in [
            "session-id",
            "session_id",
            "thread-id",
            "x-client-request-id",
        ] {
            assert_eq!(headers.get(name).unwrap().to_str().unwrap(), alias, "{name}");
        }
        assert_eq!(
            headers.get("x-codex-window-id").unwrap().to_str().unwrap(),
            format!("{alias}:2")
        );
        let meta: Value = serde_json::from_str(
            headers
                .get("x-codex-turn-metadata")
                .unwrap()
                .to_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(meta["session_id"], json!(alias));
        assert_eq!(meta["thread_id"], json!(alias));
        assert_eq!(meta["window_id"], json!(format!("{alias}:2")));
        assert_eq!(headers.get("authorization").unwrap(), "Bearer keep");
        assert_eq!(headers.get("originator").unwrap(), "codex_cli_rs");
    }

    #[test]
    fn sanitize_missing_and_orphan_outputs() {
        let mut body = json!({
            "model": "gpt-6.3-astra",
            "input": [
                {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]},
                {"type": "function_call", "call_id": "call_valid_1", "name": "exec_command", "arguments": "{}"},
                {"type": "function_call_output", "call_id": "call_valid_1", "output": "valid result"},
                {"type": "function_call_output", "output": "missing id payload"},
                {"type": "function_call_output", "call_id": "call_orphan_99", "output": "orphan result"}
            ]
        });
        let san = sanitize_responses_body(&mut body, "/v1/responses").unwrap();
        assert_eq!(san.sanitized_count, 2);
        assert_eq!(san.missing_call_id_count, 1);
        assert_eq!(san.orphan_output_count, 1);
        assert_eq!(body["input"][2]["type"], json!("function_call_output"));
        assert_eq!(body["input"][2]["call_id"], json!("call_valid_1"));
        assert_eq!(body["input"][3]["type"], json!("message"));
        assert_eq!(body["input"][3]["role"], json!("user"));
        assert!(body["input"][3]["content"][0]["text"].as_str().unwrap().contains("missing id payload"));
        assert_eq!(body["input"][4]["type"], json!("message"));
        assert!(body["input"][4]["content"][0]["text"].as_str().unwrap().contains("orphan result"));
    }

    #[test]
    fn sanitize_delta_keeps_outputs_when_previous_response_id_present() {
        let mut body = json!({
            "model": "gpt-6.3-astra",
            "previous_response_id": "resp_prev_1",
            "input": [
                {"type": "function_call_output", "call_id": "call_from_prev", "output": "keep me"},
                {"type": "function_call_output", "output": "drop missing call_id"}
            ]
        });
        let san = sanitize_responses_body(&mut body, "/responses").unwrap();
        assert_eq!(san.missing_call_id_count, 1);
        assert_eq!(san.orphan_output_count, 0);
        assert_eq!(body["input"][0]["type"], json!("function_call_output"));
        assert_eq!(body["input"][1]["type"], json!("message"));
    }

    #[test]
    fn compact_endpoint_is_skipped() {
        let mut body = make_responses_turns(200);
        let opts = CompactorOptions::default();
        assert!(compact_request_body(&mut body, &opts, "/v1/responses/compact").is_none());
        assert!(is_compact_path("/v1/responses/compact/"));
        assert!(!is_compact_path("/v1/responses"));
    }

    #[test]
    fn snapshot_roundtrip_hydrates_previous_response() {
        clear_response_snapshots();
        let input = vec![json!({"type": "message", "role": "user", "content": "hi"})];
        let output = vec![json!({"type": "function_call", "call_id": "c1", "name": "x", "arguments": "{}"})];
        save_response_snapshot("resp_1", &input, &output);
        let mut body = json!({
            "previous_response_id": "resp_1",
            "input": [{"type": "function_call_output", "call_id": "c1", "output": "ok"}]
        });
        assert!(hydrate_previous_response(&mut body));
        assert!(body.get("previous_response_id").is_none());
        assert_eq!(body["input"].as_array().unwrap().len(), 3);
        clear_response_snapshots();
    }

    #[test]
    fn fnv1a_matches_js_reference() {
        assert_eq!(fnv1a_hex("hello"), "4f9f2cab7d");
    }

    #[tokio::test]
    async fn apply_hydrates_then_compacts() {
        clear_response_snapshots();
        let opts = CompactorOptions::from_json(
            &json!({"enabled": true, "maxTurns": 20, "keepRecentTurns": 6}),
        );
        let body = make_responses_turns(20);
        // 把其中一轮的输出拆成 previous_response_id 增量，模拟 Codex 的链式请求
        let delta_only = json!({"type": "function_call_output", "call_id": "call_20", "output": "Output:\nok 20"});
        save_response_snapshot(
            "resp_chain",
            body["input"].as_array().unwrap(),
            std::slice::from_ref(&delta_only),
        );
        let mut follow_up = json!({
            "model": "gpt-6.3-astra",
            "prompt_cache_key": "sess-123",
            "previous_response_id": "resp_chain",
            "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "go on"}]}]
        });
        let res = apply_codex_responses_body_with(&mut follow_up, "/v1/responses", &opts)
            .await
            .expect("compaction result");
        assert!(res.compacted);
        assert!(follow_up.get("previous_response_id").is_none());
        assert_ne!(follow_up["prompt_cache_key"], json!("sess-123"));
        clear_response_snapshots();
    }

    #[test]
    fn compact_chat_body_folds_old_turns() {
        let mut messages = vec![json!({"role": "user", "content": "start"})];
        for i in 1..=20 {
            messages.push(json!({"role": "assistant", "content": format!("reply {i}")}));
            messages.push(json!({"role": "user", "content": format!("next {i}")}));
        }
        let mut body = json!({"model": "m", "messages": messages});
        let opts = CompactorOptions::from_json(&json!({"enabled": true, "maxTurns": 20, "keepRecentTurns": 6}));
        let res = compact_request_body(&mut body, &opts, "/v1/chat/completions").unwrap();
        assert!(res.compacted);
        assert_eq!(res.before_turns, 20);
        assert!(res.after_turns < 20);
    }

    #[test]
    #[serial]
    fn save_config_json_merges_clamps_and_keeps_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("XINGCHI_COMPACTOR_HOME", dir.path());
        std::fs::write(
            dir.path().join("config.json"),
            r#"{"enabled":true,"maxDigestChars":48000,"customKey":"keep-me"}"#,
        )
        .unwrap();

        let saved = save_config_json(&json!({
            "maxTurns": 200,
            "keepRecentTurns": 30,
            "mode": "handoff",
            "imageGuard": false,
            "unknownField": 1,
        }))
        .unwrap();
        // maxTurns 夹到 10..98
        assert_eq!(saved["maxTurns"], json!(98));
        assert_eq!(saved["keepRecentTurns"], json!(30));
        assert_eq!(saved["mode"], json!("handoff"));
        assert_eq!(saved["imageGuard"], json!(false));
        assert_eq!(saved["enabled"], json!(true));

        let on_disk: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("config.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(on_disk["customKey"], json!("keep-me"));
        assert_eq!(on_disk["maxDigestChars"], json!(48000));
        assert!(on_disk.get("unknownField").is_none());

        let opts = CompactorOptions::load_from_file();
        assert!(opts.handoff);
        assert_eq!(opts.max_turns, 98);
        assert_eq!(opts.keep_recent_turns, 30);
        assert!(!opts.image_guard);

        std::env::remove_var("XINGCHI_COMPACTOR_HOME");
    }

    #[tokio::test]
    #[serial]
    async fn apply_records_stats_and_remaining_turns() {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("XINGCHI_COMPACTOR_HOME", dir.path());
        std::fs::write(
            dir.path().join("config.json"),
            r#"{"enabled":true,"imageGuard":false,"maxTurns":20,"keepRecentTurns":6}"#,
        )
        .unwrap();
        reset_stats_for_test();

        let mut below = make_responses_turns(19);
        let res = apply_codex_responses_body(&mut below, "/v1/responses")
            .await
            .expect("compaction result");
        assert!(!res.compacted);
        let opts = CompactorOptions::load_from_file();
        let snap = stats_snapshot(&opts);
        assert_eq!(snap.total_requests, 1);
        assert_eq!(snap.compacted, 0);
        assert_eq!(snap.last_observed_turns, 19);
        assert_eq!(snap.remaining_turns, 1);

        let mut at = make_responses_turns(20);
        let res = apply_codex_responses_body(&mut at, "/v1/responses")
            .await
            .expect("compaction result");
        assert!(res.compacted);
        let snap = stats_snapshot(&opts);
        assert_eq!(snap.total_requests, 2);
        assert_eq!(snap.compacted, 1);
        assert_eq!(snap.last_observed_turns as usize, res.after_turns);
        assert_eq!(snap.remaining_turns, 20usize.saturating_sub(res.after_turns));

        std::env::remove_var("XINGCHI_COMPACTOR_HOME");
    }
}
