# MLA HTTP トークンローテーション手順（Linux）

## 方針
- トークンは `~/.config/mla/mla-mcp.env` にのみ保持する。
- ローテーション後は CloudGPT 側・利用クライアント側の Bearer ヘッダーも同時に更新する。

## 手順
1. 新しいランダムトークンを生成：
   ```bash
   NEW_TOKEN=$(openssl rand -hex 20) && echo "MLA_HTTP_TOKEN=$NEW_TOKEN" > ~/.config/mla/mla-mcp.env
   ```
2. サービス再起動：
   ```bash
   systemctl --user restart mla-mcp
   ```
3. 動作確認（HTTP モード）：
   ```bash
   curl -s http://127.0.0.1:18130/health
   ```
4. 利用側（CloudGPT 等）の設定を更新し、旧トークンでのアクセスが拒否されることを確認。

## 推奨頻度
- 定期ローテーション：90日ごと、または運用上の Suspicion があるとき。
