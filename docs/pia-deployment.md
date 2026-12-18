# PIA Deployment

## 起動手順

### stdio モード
`pig mcp-server --root <ROOT>` を実行して起動する。標準入出力経由で通信するため、クライアント側から直接プロセスを起動し、stdin/stdout をパイプ接続する。

### Streamable HTTP モード
環境変数を設定してから起動する：
- `PIA_HTTP_BIND=127.0.0.1:18130` でバインド先ポートを指定
- `PIA_HTTP_TOKEN=<TOKEN>` で認証トークンを設定
- `pig mcp-http --root <ROOT>` を実行

## 停止手順

### stdio モード
クライアント側でプロセスを終了させる（Ctrl+C または SIGTERM）。

### Streamable HTTP モード
`/health` エンドポイントへのリクエストが応答しなくなるまで待機する。または、起動時に指定したポートに対して `curl -X POST http://127.0.0.1:18130/shutdown` を送信して停止する（オプション）。

## 正常性確認手順

### stdio モード
クライアントが接続後、初期化メッセージを受信できることを確認する。エラーがない限り正常に動作している。

### Streamable HTTP モード
- `/health` エンドポイントにアクセスし、200 OK が返ることを確認する
- `/mcp` エンドポイントに対して有効な Bearer トークン付きのリクエストを送り、応答が返ってくることを確認する

## 運用ルール

### Bearer認証必須
すべての HTTP リクエストには `Authorization: Bearer <TOKEN>` ヘッダーを含める必要がある。トークンが一致しない場合、サーバーは 401 Unauthorized を返す。

### セキュリティ考慮事項
- トークンは環境変数経由で渡すこと（コマンドライン引数に直接書かない）
- バインド先は可能な限りローカルホスト（127.0.0.1）に限定し、外部公開しない
- トークンの更新は定期的に行う

### ログ管理
stdio モードでは標準出力・標準エラーを適切にリダイレクトしてログとして保存する。HTTP モードではサーバーが提供するログ機能を使用するか、リバースプロキシ経由でアクセスログを取得する。


---

## Windows 常駐運用（Task Scheduler スタートアップ自動起動）

> **注記（コード署名について）**: Windows 実行バイナリおよびスクリプトの署名問題は別プロジェクト（別PJ）で解決済みです。本手順では署名済みバイナリ／許可済み環境を前提とします。

### 1. 起動スクリプト
[scripts/pia-startup.ps1](../scripts/pia-startup.ps1) を使用します。`mcp-http` の起動、ログ記録（`logs/pia-http.log`）、異常終了時の自動再起動を行います。

### 2. タスクスケジューラ登録例（PowerShell管理者実行）
```powershell
$Action = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File T:\Develop\COSM-BRG-ECO\PageIndex2GPT\scripts\pia-startup.ps1"
$Trigger = New-ScheduledTaskTrigger -AtStartup
$Principal = New-ScheduledTaskPrincipal -UserId "SYSTEM" -LogonType ServiceAccount -RunLevel Highest
Register-ScheduledTask -TaskName "PIA-HTTP-MCP" -Action $Action -Trigger $Trigger -Principal $Principal -Description "PageIndex2AI (PIA) HTTP MCP Server"
```
※ 既存の `systemd` 手順は Linux 用としてそのまま維持します。


---

## Cloudflare Tunnel による HTTPS 公開手順（PIA Remote MCP）

### 1. `cloudflared` の導入
```powershell
Invoke-WebRequest -Uri "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe" -OutFile "C:\Work\PIA\cloudflared.exe" -UseBasicParsing
```

### 2. トンネル起動と HTTPS URL 取得
1. `PIA-MCP`（`http://127.0.0.1:18130`）を起動した状態で、以下を実行します。
   ```powershell
   C:\Work\PIA\cloudflared.exe tunnel --url http://127.0.0.1:18130
   ```
2. コンソール（または `--logfile`）に出力される `https://<subdomain>.trycloudflare.com` を確認します。
3. クラウドGPT側の Remote MCP Endpoint に `https://<subdomain>.trycloudflare.com/mcp` と `Authorization: Bearer <PIA_HTTP_TOKEN>` を設定します。


### 4. 各クライアント別 Remote MCP 接続設定（GPT / Claude / Gemini / Grok）
発行された HTTPS URL（例: `https://<subdomain>.trycloudflare.com/mcp`）と Bearer トークンを各クライアントの Remote MCP 設定へ登録します。

- **ChatGPT / Claude / Gemini / Grok 共通設定値:**
  - **Transport**: Streamable HTTP / Remote MCP
  - **Endpoint URL**: `https://<subdomain>.trycloudflare.com/mcp`
  - **Authentication**: Bearer Token (`Authorization: Bearer <PIA_HTTP_TOKEN>`)
  - **公開範囲**: `C:\Work\PIA\世界考察` のみ
