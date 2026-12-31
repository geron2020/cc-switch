//! Codex 百轮自动压缩（内置 turn compactor）的设置面板命令。
//!
//! 设置读写与独立版 XingchiCompactor 共用 `~/.xingchi-compactor/config.json`
//! （可用 `XINGCHI_COMPACTOR_HOME` 覆盖），压缩引擎每次请求都会重新读取它。

use crate::proxy::turn_compactor::{self, CompactorOptions};
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnCompactorStats {
    pub total_requests: u64,
    pub compacted: u64,
    pub last_observed_turns: u64,
    pub remaining_turns: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnCompactorStatus {
    /// 规范化后的完整配置（enabled / imageGuard / mode / maxTurns / keepRecentTurns ...）
    pub config: Value,
    pub stats: TurnCompactorStats,
    /// config.json 的路径（界面展示用）
    pub config_path: Option<String>,
}

fn build_status() -> TurnCompactorStatus {
    let raw = turn_compactor::load_config_json();
    let config = turn_compactor::normalized_config_json(&raw);
    let opts = CompactorOptions::from_json(&raw);
    let snapshot = turn_compactor::stats_snapshot(&opts);
    TurnCompactorStatus {
        config,
        stats: TurnCompactorStats {
            total_requests: snapshot.total_requests,
            compacted: snapshot.compacted,
            last_observed_turns: snapshot.last_observed_turns,
            remaining_turns: snapshot.remaining_turns,
        },
        config_path: turn_compactor::config_file_path().map(|p| p.display().to_string()),
    }
}

#[tauri::command]
pub fn get_turn_compactor_status() -> TurnCompactorStatus {
    build_status()
}

#[tauri::command]
pub fn save_turn_compactor_config(config: Value) -> Result<TurnCompactorStatus, String> {
    turn_compactor::save_config_json(&config)?;
    log::info!(
        "[Codex] Turn compactor config saved: enabled={} imageGuard={}",
        config.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        config.get("imageGuard").and_then(Value::as_bool).unwrap_or(true),
    );
    Ok(build_status())
}
