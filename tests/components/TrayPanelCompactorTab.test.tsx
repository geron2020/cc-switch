import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CompactorTab } from "@/tray-panel/CompactorTab";
import type { TurnCompactorStatus } from "@/lib/api/turnCompactor";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { resolvedLanguage: "en", language: "en" },
  }),
}));

const { getStatus, saveConfig } = vi.hoisted(() => ({
  getStatus: vi.fn(),
  saveConfig: vi.fn(),
}));
vi.mock("@/lib/api/turnCompactor", () => ({
  turnCompactorApi: { getStatus, saveConfig },
}));

function makeStatus(
  enabled: boolean,
  total: number,
  compacted: number,
): TurnCompactorStatus {
  return {
    config: {
      enabled,
      imageGuard: true,
      allowWebSocket: false,
      mode: "checkpoint",
      maxTurns: 85,
      keepRecentTurns: 25,
      handoffKeepTurns: 12,
      rotateCacheKey: true,
      chunkedDigest: true,
      isolateBranchCacheKey: true,
      preserveAdditionalTools: true,
      maxDigestChars: 48000,
    },
    stats: {
      totalRequests: total,
      compacted,
      lastObservedTurns: 20,
      remainingTurns: 65,
    },
    configPath: "/tmp/.xingchi-compactor/config.json",
  };
}

describe("tray panel CompactorTab", () => {
  beforeEach(() => {
    getStatus.mockReset();
    saveConfig.mockReset();
  });

  it("shows the stats and refreshes them every 2 seconds while visible", async () => {
    vi.useFakeTimers();
    try {
      getStatus.mockResolvedValueOnce(makeStatus(true, 120, 3));
      render(<CompactorTab refreshKey={1} visible />);
      await act(async () => {
        await Promise.resolve();
      });
      expect(screen.getByText("120")).toBeInTheDocument();
      expect(
        screen.getByRole("switch", {
          name: "settings.turnCompactor.enabled",
        }),
      ).toHaveAttribute("aria-checked", "true");

      getStatus.mockResolvedValueOnce(makeStatus(true, 121, 4));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2000);
      });
      expect(screen.getByText("121")).toBeInTheDocument();
      expect(screen.getByText("4")).toBeInTheDocument();
      expect(getStatus).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not poll while hidden", async () => {
    getStatus.mockResolvedValue(makeStatus(true, 120, 3));
    render(<CompactorTab refreshKey={1} visible={false} />);
    await act(async () => {
      await Promise.resolve();
    });
    expect(getStatus).not.toHaveBeenCalled();
  });

  it("toggles the enabled switch via saveConfig", async () => {
    getStatus.mockResolvedValueOnce(makeStatus(true, 120, 3));
    saveConfig.mockResolvedValueOnce(makeStatus(false, 120, 3));
    render(<CompactorTab refreshKey={1} visible />);
    const toggle = await screen.findByRole("switch", {
      name: "settings.turnCompactor.enabled",
    });
    fireEvent.click(toggle);
    await act(async () => {
      await Promise.resolve();
    });
    expect(saveConfig).toHaveBeenCalledWith({ enabled: false });
    expect(toggle).toHaveAttribute("aria-checked", "false");
  });
});
