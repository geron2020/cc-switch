import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TurnCompactorSettings } from "@/components/settings/TurnCompactorSettings";
import type {
  TurnCompactorConfig,
  TurnCompactorStatus,
} from "@/lib/api/turnCompactor";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: { count?: number }) =>
      opts?.count !== undefined ? String(opts.count) : key,
  }),
}));

const { toastError } = vi.hoisted(() => ({ toastError: vi.fn() }));
vi.mock("@/lib/toast", () => ({ toast: { error: toastError } }));

const { getStatus, saveConfig } = vi.hoisted(() => ({
  getStatus: vi.fn(),
  saveConfig: vi.fn(),
}));
vi.mock("@/lib/api/turnCompactor", () => ({
  turnCompactorApi: { getStatus, saveConfig },
}));

const CONFIG: TurnCompactorConfig = {
  enabled: true,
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
};

function makeStatus(
  overrides: Partial<TurnCompactorConfig> = {},
): TurnCompactorStatus {
  return {
    config: { ...CONFIG, ...overrides },
    stats: {
      totalRequests: 12,
      compacted: 3,
      lastObservedTurns: 20,
      remainingTurns: 65,
    },
    configPath: "/tmp/.xingchi-compactor/config.json",
  };
}

const key = (name: string) => `settings.turnCompactor.${name}`;

async function renderLoaded(overrides: Partial<TurnCompactorConfig> = {}) {
  getStatus.mockResolvedValueOnce(makeStatus(overrides));
  render(<TurnCompactorSettings />);
  await screen.findByRole("spinbutton", { name: key("maxTurns") });
}

describe("TurnCompactorSettings", () => {
  beforeEach(() => {
    getStatus.mockReset();
    saveConfig.mockReset();
    toastError.mockReset();
  });

  it("renders config, presets and stats from the backend", async () => {
    await renderLoaded();
    expect(
      screen.getByRole("spinbutton", { name: key("maxTurns") }),
    ).toHaveProperty("value", "85");
    expect(
      screen.getByRole("spinbutton", { name: key("keepRecentTurns") }),
    ).toHaveProperty("value", "25");
    expect(
      screen.getByRole("button", { name: "85" }).getAttribute("aria-pressed"),
    ).toBe("true");
    expect(screen.getByText("12")).toBeTruthy();
    expect(screen.getByText("3")).toBeTruthy();
    expect(screen.getByText("65")).toBeTruthy();
    expect(
      screen.getByText(/settings\.turnCompactor\.configPath/),
    ).toBeTruthy();
  });

  it("saves the preset maxTurns", async () => {
    saveConfig.mockResolvedValueOnce(makeStatus({ maxTurns: 70 }));
    await renderLoaded();
    fireEvent.click(screen.getByRole("button", { name: "70" }));
    await waitFor(() =>
      expect(saveConfig).toHaveBeenCalledWith({ maxTurns: 70 }),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("spinbutton", { name: key("maxTurns") }),
      ).toHaveProperty("value", "70"),
    );
  });

  it("only saves a valid maxTurns draft on blur", async () => {
    await renderLoaded();
    const input = screen.getByRole("spinbutton", { name: key("maxTurns") });
    fireEvent.change(input, { target: { value: "200" } });
    fireEvent.blur(input);
    expect(saveConfig).not.toHaveBeenCalled();
    expect(input).toHaveProperty("value", "85");

    saveConfig.mockResolvedValueOnce(makeStatus({ maxTurns: 92 }));
    fireEvent.change(input, { target: { value: "92" } });
    fireEvent.blur(input);
    await waitFor(() =>
      expect(saveConfig).toHaveBeenCalledWith({ maxTurns: 92 }),
    );
  });

  it("writes both keep fields when the mode is handoff", async () => {
    saveConfig.mockResolvedValueOnce(
      makeStatus({
        mode: "handoff",
        keepRecentTurns: 10,
        handoffKeepTurns: 10,
      }),
    );
    await renderLoaded({ mode: "handoff", keepRecentTurns: 12 });
    const input = screen.getByRole("spinbutton", {
      name: key("keepRecentTurns"),
    });
    fireEvent.change(input, { target: { value: "10" } });
    fireEvent.blur(input);
    await waitFor(() =>
      expect(saveConfig).toHaveBeenCalledWith({
        keepRecentTurns: 10,
        handoffKeepTurns: 10,
      }),
    );
  });

  it("shows a toast and re-reads the backend when saving fails", async () => {
    await renderLoaded();
    saveConfig.mockRejectedValueOnce(new Error("disk full"));
    getStatus.mockResolvedValueOnce(makeStatus());
    fireEvent.click(screen.getByRole("switch", { name: key("enabled") }));
    await waitFor(() =>
      expect(toastError).toHaveBeenCalledWith(
        "notifications.saveFailedGeneric",
      ),
    );
    await waitFor(() => expect(getStatus).toHaveBeenCalledTimes(2));
  });
});
