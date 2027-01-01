# CC Switch カスタム版（feat/codex-turn-compactor）

[farion1231/cc-switch](https://github.com/farion1231/cc-switch) v4.0.66 をベースにした個人用 fork で、ローカルプロキシ（127.0.0.1:15721）に Codex の会話自動圧縮を組み込んでいます。オリジナルの機能・ドキュメント・ダウンロードは上流リポジトリを参照してください。

## このブランチでの変更点

- **Codex の自動圧縮（既定 85 ターン）**：Codex が CC Switch のローカルルートを通る場合、N ターンごとに古い会話を要約に畳み込みます（既定 85 ターンで発動、直近 25 ターンを保持）。「軽量新セッション引き継ぎ」モードと `previous_response_id` スナップショット復元にも対応。設定は `~/.xingchi-compactor/config.json` を読み書きし、保存後すぐに反映されます（再起動不要）。
- **インライン画像の自動圧縮**：リクエスト内の約 950KB を超えるインライン画像を、macOS の `sips` で段階的にしきい値以下へ圧縮します。
- **Xingchi セッション ID のローテーション**：履歴の先頭を畳み込む際にセッション ID（リクエストヘッダーと `client_metadata`）も同時に切り替え、上流の「履歴の巻き戻し / プレフィックスのスライディングウィンドウ改ざん」による 400 を回避します。
- **新しい入口 UI**：メインウィンドウ左サイドバー下部の先頭（MCP の上）に独立した「自動圧縮」ページを追加。メニューバーパネルには「使用量」の隣に「圧縮」タブを追加しました。どちらも 3 つの統計数値を表示し、2 秒ごとのリアルタイム更新をオンにできます。
- **アプリ内アップデートの無効化**：「新しいバージョンあり」の通知は残しますが、ワンクリック更新・自動ダウンロード・インストールの案内は表示しません。

## 画面プレビュー

メインウィンドウ左サイドバー先頭の「自動圧縮」ページ：

![compactor page](docs/images/fork/compactor-page.png)

メニューバーパネルの「圧縮」タブ：

<img src="docs/images/fork/tray-compactor-tab.png" alt="tray compactor tab" width="320">

## ビルド

```bash
cd src
CARGO_PROFILE_RELEASE_STRIP=none CARGO_BUILD_JOBS=3 pnpm tauri build --bundles app
```

成果物は `src-tauri/target/release/bundle/macos/CC Switch.app` に生成されます（updater 署名の秘密鍵不足によるエラーは無視できます）。

## オリジナル

CC Switch 本家：[farion1231/cc-switch](https://github.com/farion1231/cc-switch)。本家の README は上流リポジトリの `README.md` / `README_JA.md` などを参照してください。
