import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  turnCompactorApi,
  type TurnCompactorConfig,
  type TurnCompactorMode,
  type TurnCompactorStatus,
} from "@/lib/api/turnCompactor";
import {
  SettingsCard,
  SettingsRow,
  SettingsSwitchRow,
} from "@/components/settings/SettingsLayout";
import { cn } from "@/lib/utils";

const PRESET_TURNS = [50, 70, 85, 92] as const;
const MIN_MAX_TURNS = 10;
const MAX_MAX_TURNS = 98;
const MIN_KEEP_TURNS = 2;
/** 实时刷新开关记在本地：面板重新打开时沿用上次选择。 */
const LIVE_REFRESH_KEY = "cc-switch-turn-compactor-live-stats";
const LIVE_REFRESH_MS = 2000;

function readLiveRefresh(): boolean {
  try {
    return window.localStorage.getItem(LIVE_REFRESH_KEY) === "1";
  } catch {
    return false;
  }
}

function rememberLiveRefresh(on: boolean) {
  try {
    window.localStorage.setItem(LIVE_REFRESH_KEY, on ? "1" : "0");
  } catch {
    // 存不了不影响本次使用
  }
}

/**
 * Codex 百轮自动压缩（独立全局页 / 托盘面板共用同一套配置）。
 *
 * 配置读写 `~/.xingchi-compactor/config.json`（与独立版 XingchiCompactor 共用），
 * 压缩引擎每次请求都会重新读取，保存后立即对新请求生效。
 */
export function TurnCompactorSettings() {
  const { t } = useTranslation();
  const [status, setStatus] = useState<TurnCompactorStatus | null>(null);
  const [saving, setSaving] = useState(false);
  const [maxDraft, setMaxDraft] = useState<string>();
  const [keepDraft, setKeepDraft] = useState<string>();
  const [liveRefresh, setLiveRefresh] = useState<boolean>(readLiveRefresh);

  useEffect(() => {
    let cancelled = false;
    turnCompactorApi
      .getStatus()
      .then((next) => {
        if (!cancelled) setStatus(next);
      })
      .catch((error) => {
        console.error("Failed to load turn compactor status:", error);
        toast.error(String(error));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // 打开「实时刷新统计」时每 2 秒拉一次状态；面板卸载（离开页面）即停。
  useEffect(() => {
    if (!liveRefresh) return;
    let cancelled = false;
    let inFlight = false;
    const tick = async () => {
      if (inFlight) return;
      inFlight = true;
      try {
        const next = await turnCompactorApi.getStatus();
        if (!cancelled && next) setStatus(next);
      } catch {
        // 自动刷新失败不弹错，下次再试
      } finally {
        inFlight = false;
      }
    };
    void tick();
    const timer = window.setInterval(() => void tick(), LIVE_REFRESH_MS);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [liveRefresh]);

  const toggleLiveRefresh = (on: boolean) => {
    setLiveRefresh(on);
    rememberLiveRefresh(on);
  };

  const update = useCallback(
    async (patch: Partial<TurnCompactorConfig>) => {
      setSaving(true);
      try {
        const next = await turnCompactorApi.saveConfig(patch);
        setStatus(next);
        setMaxDraft(undefined);
        setKeepDraft(undefined);
      } catch (error) {
        console.error("Failed to save turn compactor config:", error);
        toast.error(t("notifications.saveFailedGeneric"));
        // 回读磁盘上的实际配置，避免界面与后端不一致
        try {
          setStatus(await turnCompactorApi.getStatus());
        } catch {
          // 忽略回读失败
        }
      } finally {
        setSaving(false);
      }
    },
    [t],
  );

  if (!status) return null;

  const { config, stats, configPath } = status;
  const maxTurnsText = maxDraft ?? String(config.maxTurns);
  const keepTurnsText = keepDraft ?? String(config.keepRecentTurns);

  const commitMaxTurns = () => {
    if (maxDraft === undefined) return;
    const raw = maxDraft.trim();
    const value = Number(raw);
    const valid =
      /^\d+$/.test(raw) &&
      value >= MIN_MAX_TURNS &&
      value <= MAX_MAX_TURNS &&
      value !== config.maxTurns;
    setMaxDraft(undefined);
    if (valid) void update({ maxTurns: value });
  };

  const commitKeepTurns = () => {
    if (keepDraft === undefined) return;
    const raw = keepDraft.trim();
    const value = Number(raw);
    const maxKeep = Math.max(config.maxTurns - MIN_KEEP_TURNS, MIN_KEEP_TURNS);
    const valid =
      /^\d+$/.test(raw) && value >= MIN_KEEP_TURNS && value <= maxKeep;
    setKeepDraft(undefined);
    if (!valid || value === config.keepRecentTurns) return;
    // handoff 模式下引擎优先读 handoffKeepTurns，两个字段一起写保持一致
    void update(
      config.mode === "handoff"
        ? { keepRecentTurns: value, handoffKeepTurns: value }
        : { keepRecentTurns: value },
    );
  };

  const keepMax = Math.max(config.maxTurns - MIN_KEEP_TURNS, MIN_KEEP_TURNS);

  return (
    <div className="space-y-4">
      <SettingsCard>
        <SettingsSwitchRow
          label={t("settings.turnCompactor.enabled")}
          description={t("settings.turnCompactor.enabledDescription")}
          checked={config.enabled}
          disabled={saving}
          onCheckedChange={(enabled) => void update({ enabled })}
        />
        <SettingsSwitchRow
          label={t("settings.turnCompactor.imageGuard")}
          description={t("settings.turnCompactor.imageGuardDescription")}
          checked={config.imageGuard}
          disabled={saving}
          onCheckedChange={(imageGuard) => void update({ imageGuard })}
        />
        <SettingsRow
          label={t("settings.turnCompactor.maxTurns")}
          description={t("settings.turnCompactor.maxTurnsDescription")}
          control={
            <Input
              type="number"
              min={MIN_MAX_TURNS}
              max={MAX_MAX_TURNS}
              step={1}
              value={maxTurnsText}
              disabled={saving}
              aria-label={t("settings.turnCompactor.maxTurns")}
              onChange={(event) => setMaxDraft(event.target.value)}
              onBlur={commitMaxTurns}
              onKeyDown={(event) => {
                if (event.key === "Enter") commitMaxTurns();
              }}
              className="w-20 tabular-nums"
            />
          }
        >
          <div className="flex flex-wrap gap-2">
            {PRESET_TURNS.map((turns) => (
              <button
                key={turns}
                type="button"
                disabled={saving}
                aria-pressed={config.maxTurns === turns}
                onClick={() =>
                  config.maxTurns !== turns && void update({ maxTurns: turns })
                }
                className={cn(
                  "h-7 rounded-full border px-3 text-caption transition-colors",
                  config.maxTurns === turns
                    ? "border-route bg-route-soft font-medium text-route"
                    : "border-border text-fg-2 hover:bg-hover",
                )}
              >
                {t("settings.turnCompactor.preset", { count: turns })}
              </button>
            ))}
          </div>
        </SettingsRow>
        <SettingsRow
          label={t("settings.turnCompactor.keepRecentTurns")}
          description={t("settings.turnCompactor.keepRecentTurnsDescription")}
          control={
            <Input
              type="number"
              min={MIN_KEEP_TURNS}
              max={keepMax}
              step={1}
              value={keepTurnsText}
              disabled={saving}
              aria-label={t("settings.turnCompactor.keepRecentTurns")}
              onChange={(event) => setKeepDraft(event.target.value)}
              onBlur={commitKeepTurns}
              onKeyDown={(event) => {
                if (event.key === "Enter") commitKeepTurns();
              }}
              className="w-20 tabular-nums"
            />
          }
        />
        <SettingsRow
          label={t("settings.turnCompactor.mode")}
          description={t("settings.turnCompactor.modeDescription")}
          control={
            <Select
              value={config.mode}
              disabled={saving}
              onValueChange={(value) =>
                void update({ mode: value as TurnCompactorMode })
              }
            >
              <SelectTrigger
                className="h-9 w-44"
                aria-label={t("settings.turnCompactor.mode")}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="checkpoint">
                  {t("settings.turnCompactor.modeCheckpoint")}
                </SelectItem>
                <SelectItem value="handoff">
                  {t("settings.turnCompactor.modeHandoff")}
                </SelectItem>
              </SelectContent>
            </Select>
          }
        />
        <SettingsSwitchRow
          label={t("settings.turnCompactor.liveRefresh")}
          description={t("settings.turnCompactor.liveRefreshDescription")}
          checked={liveRefresh}
          onCheckedChange={toggleLiveRefresh}
        />
      </SettingsCard>

      <div className="space-y-2">
        <dl className="grid grid-cols-3 gap-2">
          {[
            {
              label: t("settings.turnCompactor.statsTotal"),
              value: stats.totalRequests,
            },
            {
              label: t("settings.turnCompactor.statsCompacted"),
              value: stats.compacted,
            },
            {
              label: t("settings.turnCompactor.statsRemaining"),
              value: stats.remainingTurns,
            },
          ].map(({ label, value }) => (
            <div
              key={label}
              className="rounded-panel border border-border bg-surface px-3 py-3 text-center"
            >
              <dd className="m-0 text-strong font-semibold tabular-nums text-fg-1">
                {value.toLocaleString()}
              </dd>
              <dt className="mt-0.5 text-caption text-fg-2">{label}</dt>
            </div>
          ))}
        </dl>
        <p className="text-caption text-fg-2">
          {t("settings.turnCompactor.statsHint")}
          {configPath
            ? ` · ${t("settings.turnCompactor.configPath", { path: configPath })}`
            : ""}
        </p>
      </div>
    </div>
  );
}
