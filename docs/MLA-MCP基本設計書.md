# MLA-MCP 基本設計書

## 1. 目的と位置づけ
`MLA-MCP` は、MemoryLibrary2AI（MLA）の知識ベース・原本検索エンジンを、ローカルAIおよびクラウドGPT等の外部MCPクライアントから安全かつ高速に利用するための常駐MCPサーバー基盤である。

- **製品名**: MemoryLibrary2AI (`MLA`)
- **サービス名**: `MLA-MCP`
- **APIバージョン**: `mla-mcp-api-v1`
- **MCPプロトコル**: `2026-07-28`（`2025-11-25` 後方互換維持、`resultType: "complete"` 必須対応）

---

## 2. システム構成・通信経路

```text
[ローカルAI / CLI] ──(stdio JSON-RPC)──▶ mla.exe mcp-server --config mla-config.json
                                              └─ root: C:\Work\MLA\MemoryLibrary

[クラウドGPT] ──(HTTPS + Bearer)──▶ [TLS終端 (cloudflared等)]
                                              │ (http://127.0.0.1:18130/mcp)
                                              ▼
                                     mla.exe mcp-http --config mla-remote-config.json
                                              └─ root: C:\Work\MLA\世界考察
```

### 2.1 2系統の接続モード
1. **ローカル stdio モード (`mcp-server`)**
   - ローカルクライアントから子プロセスとして起動。
   - 設定ファイル（`--config` / `MLA_CONFIG` / `mla-config.json`）から `root` を解決。
2. **リモート HTTP モード (`mcp-http`)**
   - `127.0.0.1:18130` で待ち受け、TLS終端プロキシ（Cloudflare Tunnel / Tailscale Funnel 等）経由でクラウドGPTへ公開。

---

## 3. 設定分離と公開範囲制御

| 項目 | ローカル通常運用 | リモート公開運用 (`MLA-MCP`) |
|---|---|---|
| 設定ファイル | `C:\Work\MLA\mla-config.json` | `C:\Work\MLA\mla-remote-config.json` |
| 格納ルート (`root`) | `C:\Work\MLA\MemoryLibrary` | `C:\Work\MLA\世界考察` |
| 公開範囲 | ローカル全原本 | **世界考察辞書のみに限定** |

設定ファイルを分離することで、既存の `MemoryLibrary` データおよびローカル接続環境に影響を与えずにリモート公開範囲を限定する。

---

## 4. 認証・認可・保護設計

1. **Bearer トークン認証（HTTPモード）**
   - 環境変数（`bearer_token_env`: `MLA_HTTP_TOKEN`）のトークンと `Authorization: Bearer <token>` ヘッダを厳格照合。
   - 不一致・欠落時は `HTTP 401 Unauthorized` を返却（`/health` エンドポイントのみ認証不要）。
2. **原本単位のスコープ認可**
   - `AuthContext::can_read()` および `AuthContext::allows_scope(&sha)` を全取得系ツールで強制。
   - `forget` 済み原本（Tombstone化済み）へのアクセス・検索・再登録を拒否。
3. **リソース保護（`MlaConfig` 適用）**
   - `max_request_bytes`: 超過時 `413 Payload Too Large`
   - `max_concurrent_conns`: 超過時 `503 Service Unavailable`
   - `timeout_secs`: ソケット Read/Write タイムアウト適用

---

## 5. 提供ツール（全13 Tool）
`stdio` / `HTTP` 共通で `memlib2ai_core::mla::tool_definitions()` および `dispatch_tool()` を使用し、両経路で完全一致する。

- **Discovery**: `mla_capabilities`, `mla_status`, `mla_list_sources`, `mla_find_sources`, `mla_inspect`
- **Retrieval**: `mla_search`（FM-index / `needle_hex` / `cursor` / `limit` / `Receipt`）, `mla_children`, `mla_read`（`R0`-`R3`/`RAW`・bit境界）, `mla_read_many`（`complete`/`partial`）, `mla_verify`（Generation照合）, `mla_children`, `mla_read`
- **Register**: `mla_register`

---

## 6. 常駐運用（Windows）
- **起動ラッパー**: `C:\Work\MLA\mla-mcp-service.ps1`（`logs/mla-mcp.log` へ出力、異常終了時 5 秒待機後に自動再起動）
- **サービス管理**: Windows Task Scheduler (`MLA-MCP`)
- **秘密情報管理**: `MLA_HTTP_TOKEN` 等の秘密鍵は Git・ログ・配布物に含めず、実行環境の環境変数でのみ保持する。
