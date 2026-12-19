# MLA 運用手順 (Operations)

## Windows 特有の停止・再起動手順

### 1. 停止手順
`scripts/mla-startup.ps1` は異常終了時に自動再起動するループ構造になっています。完全に停止する場合は、**タスクスケジューラ（またはラッパープロセス）を先に停止**してから `mla.exe` を停止してください。

```powershell
# 1. タスクスケジューラから停止
Stop-ScheduledTask -TaskName "MLA-HTTP-MCP"

# 2. 残存する mla プロセスを停止
Stop-Process -Name "mla" -Force -ErrorAction SilentlyContinue
```

### 2. 再起動手順
```powershell
Stop-ScheduledTask -TaskName "MLA-HTTP-MCP"
Stop-Process -Name "mla" -Force -ErrorAction SilentlyContinue
Start-ScheduledTask -TaskName "MLA-HTTP-MCP"
```

### 3. ログ確認
```powershell
Get-Content "T:\Develop\COSM-BRG-ECO\MemLib2AI\logs\mla-http.log" -Tail 50 -Wait
```


---

## MLA-MCP 常駐デーモン運用（世界考察限定・リモートMCP向け）

### 1. 設定分離
- ローカル用（既存）: `C:\Work\MLA\mla-config.json` (`root: C:\Work\MLA\MemoryLibrary`)
- リモートMCP用（世界考察限定）: `C:\Work\MLA\mla-remote-config.json` (`root: C:\Work\MLA\世界考察`)

### 2. 起動・停止・再起動手順（Task Scheduler: `MLA-MCP`）
```powershell
# 起動（事前に環境変数 MLA_HTTP_TOKEN を設定）
Start-ScheduledTask -TaskName "MLA-MCP"

# 停止
Stop-ScheduledTask -TaskName "MLA-MCP"
Stop-Process -Name "mla" -Force -ErrorAction SilentlyContinue

# 再起動
Stop-ScheduledTask -TaskName "MLA-MCP"
Stop-Process -Name "mla" -Force -ErrorAction SilentlyContinue
Start-ScheduledTask -TaskName "MLA-MCP"
```

### 3. HTTPS リモート公開（Cloudflare Tunnel 例）
ローカル待受 `http://127.0.0.1:18130/mcp` に対し、`cloudflared` 等で HTTPS 終端を行います。
```powershell
cloudflared tunnel --url http://127.0.0.1:18130
```
発行された `https://<subdomain>.trycloudflare.com/mcp` をクラウドGPT側の Remote MCP Endpoint として登録し、`Authorization: Bearer <MLA_HTTP_TOKEN>` を設定してください。


### 4. OAuth 2.1 自動検出・認証（ChatGPT カスタムMCP向け）
`mla.exe mcp-http` は MCP Authorization (OAuth 2.1 + Dynamic Client Registration) に対応しています。
- `/.well-known/oauth-protected-resource`
- `/.well-known/oauth-authorization-server`
- `/oauth/register` / `/oauth/authorize` / `/oauth/token`
- 未認証アクセス時は `401 Unauthorized` と `WWW-Authenticate: Bearer resource_metadata="..."` を返却します。

#### ChatGPT 登録画面への入力値
- **名前**: `MLA-World-Review`
- **MCP サーバー URL**: `https://<subdomain>.trycloudflare.com/mcp`
- **認証**: **OAuth** を選択（自動検出により OAuth クライアント登録〜認可コード交換が自動実行されます）
