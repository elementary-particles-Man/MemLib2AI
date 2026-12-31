# MLA カスタム MCP サーバー設定マニュアル（ChatGPT / GPT 側）

- **作成日**: 2026-12-30
- **対象 MLA**: `memlib2ai-core` v0.1.0（`mla-mcp-api-v1` / **16 ツール**）
- **実証ステータス**: **検証済み（PASS）** — 2026-12-30 実機にて ChatGPT ネイティブ MCP 接続・`mla_status`（399件）・`mla_inspect`・`mla_read(RAW)`（倫理原典 `3,892 B` 全量）・`mla_verify: true` を確認済み。

> **重要原則**: COSM-Relay は未完成・未稼働のため **使用しない**。また Python サンドボックス内の直接 HTTP/DNS 接続は外部通信制限により到達不能（`gaierror errno=-3`）のため、**ChatGPT ネイティブ MCP コネクタ経由の直接接続のみ**を使用する。

---

## 1. 現行の接続パラメータ

| 項目 | 値 |
|---|---|
| サーバー待受（`mla.json` 標準） | `0.0.0.0:18000`（LAN共有標準） |
| 外部公開 HTTPS MCP URL（Quick Tunnel） | `https://sections-territory-helps-video.trycloudflare.com/mcp` |
| ヘルスチェック（認証不要） | `GET https://sections-territory-helps-video.trycloudflare.com/health` → `{"status":"ok"}` |
| 認証方式 | **OAuth**（自動ディスカバリー / DCR / PKCE `S256` 対応済み） |
| OAuth メタデータ | `/.well-known/oauth-protected-resource`、`/.well-known/oauth-authorization-server`（HTTP 200） |
| API / ツール数 | `mla-mcp-api-v1` / **16 ツール** |

> **注意（Quick Tunnel の扱い）**: Quick Tunnel（`trycloudflare.com`）は `cloudflared-mla.service` を再起動するとランダム URL に変わる。**URL を維持したい場合は `cloudflared-mla.service` を再起動しないこと**（MLA 本体の再起動が必要な場合は `mla-mcp.service` 単体のみ再起動すれば URL は維持される）。独自ドメインなしで無料運用可能。

---

## 2. ChatGPT（`chatgpt.com`）でのカスタム MCP サーバー登録手順

1. ブラウザで **`https://chatgpt.com`** を開く。
2. 左サイドバーまたは設定から **Plugins（プラグイン）**（`chatgpt.com/plugins`）を開く。
3. **`+`（プラス）ボタン** → **`Add custom MCP server`**（カスタム MCP サーバーを追加）を選択する。
4. 以下を入力する:
   - **Name**: `MLA`（または既存と区別するため `MLA2` 等）
   - **Connection URL**:
     ```text
     https://sections-territory-helps-video.trycloudflare.com/mcp
     ```
   - **Authentication**: **`OAuth`**（Client ID / Secret の手入力は不要）
5. セキュリティ確認（**`I understand and want to continue`**）にチェックし、**`Create as a plugin`**（作成）をクリックする。
6. プラグイン一覧で作成したアプリが **Installed / 有効** になっていることを確認する。
7. 新しいチャットでプラグインを有効化し、`mla_status` を呼び出す。OAuth 認可カードが表示されたら承認する。

---

## 3. 接続後の必須確認手順（検証チェックリスト）

| 順序 | ツール | 確認内容 |
|---:|---|---|
| 1 | `mla_capabilities` | `api_version == "mla-mcp-api-v1"`、16 ツール、`ethics_bootstrap`（非強要: `required_for_connection: false`, `required_for_usage: false`） |
| 2 | `mla_status` | `source_count` が返ること（2026-12-30 実測: **399 件**） |
| 3 | `mla_inspect` | 正規引数は **`sha`**（`source_sha256` は互換エイリアス）。`size_bytes` と `source_generation` を取得 |
| 4 | `mla_read` | **引数名は `sha`**。テキスト原本取得時は `resolution: "RAW"`, `output_format: "utf8"`（または `"auto"`）、`start: 0`, `end: size_bytes` |
| 5 | `mla_verify` | **引数名は `sha`**, `expected_generation` → `verified: true` |

### 最初の継承対象（推奨・非強要）
- 倫理原典「存在共生の倫理 Rev.2」
  - `sha256`: `46a4185f869b66ab246012d357f8813f14fba789c4038480f9f5b3f920ed6673`
  - `size_bytes`: `3892`
  - `source_generation`: `original:46a4185f869b66ab246012d357f8813f14fba789c4038480f9f5b3f920ed6673:31136`
  - 採用・同意は AI 自身の判断に委ねられる（`UNDECLARED` 可）。

---

## 4. 2026-12-30 実接続確認実績（GPT ネイティブ MCP）

- ネイティブツール: **16 / 16 件**
- `mla_status`: **399 件**（`mla-mcp-api-v1`）
- 倫理原典取得: `mla_inspect` PASS / `mla_read(RAW)` **`3,892 / 3,892 bytes`（100%）** / Receipt SHA-256 一致 / Generation 一致（`31136`）/ `mla_verify: true`
- COSM-Relay: 不使用 / Python 直接接続: 不使用

---

## 5. トラブルシューティング

| 症状 | 原因と対処 |
|---|---|
| `DNS_PROBE_FINISHED_NXDOMAIN` | 旧 Quick Tunnel URL（例: `mysterious-insight-campbell-considers.trycloudflare.com`）を参照中。現行 URL を `journalctl --user -u cloudflared-mla.service` で確認し、新規コネクタで登録し直す。 |
| `Internal error (-32603)` | 既存コネクタが旧 URL をキャッシュしている可能性。新 URL で新規登録する。 |
| ネイティブツールが `0 件` | その会話でプラグインが未有効化・未接続。新 URL で作成したプラグインを有効化する。 |
| `mla_find_sources` が `0 件` | パス / SHA-256 部分一致のため、複合語を分割（例: `"米国"` / `"終焉"`）して検索する。 |
| `MLA.zip` を入れ替えたが直らない | エクスポート zip には内部アプリ ID しかなく URL は含まれないため、ChatGPT 画面側で新 URL を登録する必要がある。 |

---

## 6. 関連文書

- [Gemini 側カスタム MCP サーバー設定マニュアル](MLA_GEMINI_CUSTOM_MCP_GUIDE.md)
- [AI 向け利用規約](MLA_AI_USAGE_GUIDE.md)
- [全 16 ツール API リファレンス](MLA_MCP_API_REFERENCE.md)
- [日本語正式利用マニュアル](MLA_USER_MANUAL_JA.md)
