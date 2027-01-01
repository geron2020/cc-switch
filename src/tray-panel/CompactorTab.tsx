import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import {
  turnCompactorApi,
  type TurnCompactorStatus,
} from "@/lib/api/turnCompactor";
import { cn } from "@/lib/utils";

/** 托盘面板「压缩」页：显示状态时每 2 秒刷新一次。 */
const POLL_MS = 2000;

const ROW_HOVER = "hover:bg-black/[0.06] dark:hover:bg-white/[0.08]";
const FOCUS_RING =
  "outline-none focus-visible:ring-2 focus-visible:ring-blue-500/60";

/**
 * 托盘面板的「压缩」标签页（与主窗口「自动压缩」页共用同一份配置）：
 * 启用开关 + 三个统计数字，面板打开着就实时刷新。
 */
export function CompactorTab({
  refreshKey,
  visible,
}: {
  /** 每次弹出变一次：重新取数据 */
  refreshKey: number;
  visible: boolean;
}) {
  const { t } = useTranslation();
  const [status, setStatus] = useState<TurnCompactorStatus | null>(null);
  const [saving, setSaving] = useState(false);
  const inFlight = useRef(false);

  useEffect(() => {
    if (!visible) return;
    let cancelled = false;
    const tick = async () => {
      if (inFlight.current) return;
      inFlight.current = true;
      try {
        const next = await turnCompactorApi.getStatus();
        if (!cancelled && next) setStatus(next);
      } catch {
        // 自动刷新失败不打扰，下次再试
      } finally {
        inFlight.current = false;
      }
    };
    void tick();
    const timer = window.setInterval(() => void tick(), POLL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [visible, refreshKey]);

  const toggle = async (enabled: boolean) => {
    setSaving(true);
    try {
      const next = await turnCompactorApi.saveConfig({ enabled });
      setStatus(next);
    } catch (error) {
      console.error("[CompactorTab] 保存自动压缩开关失败", error);
    } finally {
      setSaving(false);
    }
  };

  const enabled = status?.config.enabled ?? false;
  const stats = status?.stats;

  return (
    <div className="flex flex-col gap-2.5 px-3 pb-3">
      {!status ? (
        <div className="flex h-24 items-center justify-center text-muted-foreground">
          <Loader2 className="h-4 w-4 animate-spin" />
        </div>
      ) : (
        <>
          <button
            type="button"
            role="switch"
            aria-checked={enabled}
            aria-label={t("settings.turnCompactor.enabled")}
            disabled={saving}
            onClick={() => void toggle(!enabled)}
            className={cn(
              "flex w-full items-center gap-2.5 rounded-lg bg-black/[0.04] px-2.5 py-1.5 text-left text-[13px] dark:bg-white/[0.06]",
              FOCUS_RING,
              ROW_HOVER,
            )}
          >
            <span className="flex-1">
              {t("settings.turnCompactor.enabled")}
            </span>
            <span
              className={cn(
                "relative h-[18px] w-8 shrink-0 rounded-full transition-colors",
                enabled ? "bg-blue-500" : "bg-black/15 dark:bg-white/20",
              )}
            >
              <span
                className={cn(
                  "absolute top-[2px] h-[14px] w-[14px] rounded-full bg-white shadow transition-[left]",
                  enabled ? "left-[16px]" : "left-[2px]",
                )}
              />
            </span>
          </button>

          <div className="grid grid-cols-3 gap-1.5">
            {[
              {
                label: t("settings.turnCompactor.statsTotal"),
                value: stats?.totalRequests ?? 0,
              },
              {
                label: t("settings.turnCompactor.statsCompacted"),
                value: stats?.compacted ?? 0,
              },
              {
                label: t("settings.turnCompactor.statsRemaining"),
                value: stats?.remainingTurns ?? 0,
              },
            ].map(({ label, value }) => (
              <div
                key={label}
                className="min-w-0 rounded-lg bg-black/[0.04] px-2 py-1.5 text-center dark:bg-white/[0.06]"
              >
                <div className="truncate text-[17px] font-semibold leading-6 tabular-nums">
                  {value.toLocaleString()}
                </div>
                <div className="truncate text-[11px] text-muted-foreground">
                  {label}
                </div>
              </div>
            ))}
          </div>

          <div className="text-[11px] text-muted-foreground">
            {t("settings.turnCompactor.preset", {
              count: status.config.maxTurns,
            })}
            {" · "}
            {t("settings.turnCompactor.keepRecentTurns")}{" "}
            {status.config.keepRecentTurns}
          </div>
        </>
      )}
    </div>
  );
}
