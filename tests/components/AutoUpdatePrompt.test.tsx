import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { AutoUpdatePrompt } from "@/components/AutoUpdatePrompt";

const update = vi.hoisted(() => ({
  readyUpdate: null as { version: string } | null,
  routingInUse: false,
  refreshAutoUpdate: vi.fn(async () => {}),
  resetDismiss: vi.fn(),
}));

const api = vi.hoisted(() => ({
  installUpdateAndRestart: vi.fn(async () => true),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { version?: string }) =>
      options?.version ? `${key}:${options.version}` : key,
  }),
}));

vi.mock("@/contexts/UpdateContext", () => ({
  useUpdate: () => update,
}));

vi.mock("@/lib/api", () => ({
  settingsApi: api,
}));

// fork：应用内升级入口已屏蔽，后台下好的更新不再弹出安装提示（只显示"有更新"）。
describe("AutoUpdatePrompt (in-app update hidden)", () => {
  beforeEach(() => {
    localStorage.clear();
    update.readyUpdate = null;
    update.routingInUse = false;
    api.installUpdateAndRestart.mockClear();
    update.refreshAutoUpdate.mockClear();
  });

  it("renders nothing until an update has been downloaded", () => {
    const { container } = render(<AutoUpdatePrompt />);
    expect(container).toBeEmptyDOMElement();
  });

  it("stays hidden even when an update has been downloaded", () => {
    update.readyUpdate = { version: "4.1.0" };
    update.routingInUse = true;
    const { container } = render(<AutoUpdatePrompt />);

    expect(container).toBeEmptyDOMElement();
    expect(screen.queryByText("autoUpdate.installNow")).toBeNull();
    expect(api.installUpdateAndRestart).not.toHaveBeenCalled();
  });
});
