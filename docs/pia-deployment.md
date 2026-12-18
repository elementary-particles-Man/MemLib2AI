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
