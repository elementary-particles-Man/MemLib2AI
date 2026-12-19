# cloudflared named tunnel による URL 固定化手順（Linux）

## 1. Cloudflare アカウントとの接続
```bash
cloudflared tunnel login
```
ブラウザが開き、Cloudflare アカウントを選択・承認する。

## 2. 名前付きトンネルの作成
```bash
cloudflared tunnel create mla-mcp
```

## 3. 設定ファイルの作成
```bash
mkdir -p ~/.cloudflared
cat > ~/.cloudflared/mla-config.yml <<'YML'
tunnel: <TUNNEL_ID>
credentials-file: /home/flux/.cloudflared/<TUNNEL_ID>.json

ingress:
  - hostname: mla.example.com   # 自分のドメインに置き換える
    service: http://localhost:18130
  - service: http_status:404
YML
```

## 4. DNS ルーティング
Cloudflare ダッシュボードで、対象ドメインに CNAME レコードを追加してトンネルを紐付ける。

## 5. service の更新
`deploy/systemd/cloudflared-mla.service` の ExecStart を以下に変更：
```
ExecStart=/home/flux/.local/bin/cloudflared tunnel --no-autoupdate --config /home/flux/.cloudflared/mla-config.yml
```
その後 `systemctl --user daemon-reload && systemctl --user restart cloudflared-mla`。

## 6. 確認
CloudGPT 側の Remote MCP Endpoint を `https://mla.example.com/mcp` に設定し、
`Authorization: Bearer <MLA_HTTP_TOKEN>` を付与して動作を確認する。
