# CC Switch 客製版（feat/codex-turn-compactor）

基於 [farion1231/cc-switch](https://github.com/farion1231/cc-switch) v4.0.66 的個人 fork，在本地代理（127.0.0.1:15721）裡內建了 Codex 對話自動壓縮。原版功能、文件與下載請見上游倉庫。

## 這個分支改了什麼

- **Codex 百輪自動壓縮**：Codex 走 CC Switch 本地路由時，每 N 輪請求把較早的對話折疊成摘要（預設 85 輪觸發、保留最近 25 輪），同時支援「輕量新會話交接」模式和 `previous_response_id` 快照還原；設定讀寫 `~/.xingchi-compactor/config.json`，儲存即生效，無需重啟。
- **內嵌圖片自動壓縮**：請求中超過約 950KB 的內嵌圖片，經 macOS `sips` 階梯壓縮到門檻以內。
- **星馳會話識別輪換**：折疊改寫歷史前綴時同步輪換會話識別（請求標頭與 `client_metadata`），避開上游「歷史回退 / 前綴滑窗篡改」的 400 攔截。
- **新的入口介面**：主視窗側欄左下角第一欄（MCP 上方）獨立的「自動壓縮」頁；選單列面板新增「壓縮」標籤頁（在「用量」旁邊）；兩處都有三個統計數字，並可開啟每 2 秒的即時重新整理。
- **屏蔽應用內升級**：保留「偵測到新版本」提示，但不再出現一鍵更新 / 自動下載 / 安裝提示。

## 介面預覽

主視窗側欄第一欄的「自動壓縮」頁：

![compactor page](docs/images/fork/compactor-page.png)

選單列面板的「壓縮」標籤頁：

<img src="docs/images/fork/tray-compactor-tab.png" alt="tray compactor tab" width="320">

## 建置

```bash
cd src
CARGO_PROFILE_RELEASE_STRIP=none CARGO_BUILD_JOBS=3 pnpm tauri build --bundles app
```

產物在 `src-tauri/target/release/bundle/macos/CC Switch.app`（updater 簽章缺少私鑰的錯誤可忽略）。

## 原版

CC Switch 原專案：[farion1231/cc-switch](https://github.com/farion1231/cc-switch)，原版 README 見上游倉庫的 `README.md` / `README_ZH.md` 等檔案。
