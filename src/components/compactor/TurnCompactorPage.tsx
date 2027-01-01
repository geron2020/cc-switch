import { Scissors } from "lucide-react";
import { useTranslation } from "react-i18next";
import { AppPageHeader } from "@/components/shell/AppPageHeader";
import { HelpTip } from "@/components/ui/help-tip";
import { TurnCompactorSettings } from "@/components/settings/TurnCompactorSettings";

/**
 * 独立全局页：Codex 百轮自动压缩。
 *
 * 侧栏第一栏（MCP 上面）的入口进入这里；内容仍由 TurnCompactorSettings 渲染
 * （设置 → 本地路由里不再重复放一份）。
 */
export function TurnCompactorPage() {
  const { t } = useTranslation();
  return (
    <>
      <AppPageHeader
        icon={<Scissors className="h-5 w-5" strokeWidth={1.5} />}
        title={t("settings.turnCompactor.title")}
        titleExtra={
          <HelpTip title={t("settings.turnCompactor.title")}>
            {t("settings.turnCompactor.help")}
          </HelpTip>
        }
      />
      <div
        id="main-content"
        className="min-h-0 flex-1 overflow-y-auto scroll-stable"
      >
        <div className="mx-auto w-full max-w-[760px] px-6 pb-10 pt-6">
          <TurnCompactorSettings />
        </div>
      </div>
    </>
  );
}
