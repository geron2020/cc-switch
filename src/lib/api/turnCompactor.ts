/**
 * Codex 百轮自动压缩（内置 turn compactor）设置 API。
 *
 * 配置与独立版 XingchiCompactor 共用 `~/.xingchi-compactor/config.json`。
 */

import { invoke } from "@tauri-apps/api/core";

export type TurnCompactorMode = "checkpoint" | "handoff";

export interface TurnCompactorConfig {
  enabled: boolean;
  imageGuard: boolean;
  allowWebSocket: boolean;
  mode: TurnCompactorMode;
  maxTurns: number;
  keepRecentTurns: number;
  handoffKeepTurns: number;
  rotateCacheKey: boolean;
  chunkedDigest: boolean;
  isolateBranchCacheKey: boolean;
  preserveAdditionalTools: boolean;
  maxDigestChars: number;
}

export interface TurnCompactorStats {
  totalRequests: number;
  compacted: number;
  lastObservedTurns: number;
  remainingTurns: number;
}

export interface TurnCompactorStatus {
  config: TurnCompactorConfig;
  stats: TurnCompactorStats;
  configPath: string | null;
}

export const turnCompactorApi = {
  async getStatus(): Promise<TurnCompactorStatus> {
    return await invoke("get_turn_compactor_status");
  },

  async saveConfig(
    patch: Partial<TurnCompactorConfig>,
  ): Promise<TurnCompactorStatus> {
    return await invoke("save_turn_compactor_config", { config: patch });
  },
};
