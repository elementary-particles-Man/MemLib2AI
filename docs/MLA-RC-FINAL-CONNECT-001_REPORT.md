# MLA-RC-FINAL-CONNECT-001 — 最終接続・本番切替準備 完了報告書

- **作成日**: 2026-12-30
- **ステータス**: `FINAL_RC_READY_PENDING_ADMIN_SWITCH`（本番切替承認待ち）
- **対象リポジトリ**: `MemLib2AI` / `COSM-BRG-ECO`（`COSM-Relay` / `COSM-TAGG` 本体は未変更）
- **本番保護**: `mla-mcp.service` / `cloudflared-mla.service`（`http://127.0.0.1:18130`）の停止・再起動・切替・データ変更は未実施（試験前後とも `/health` = `200 {"status":"ok"}`）

---

## 1. 実装基点と最終RC固定情報

- **ベース**:
  - `MemLib2AI main`: `dd9d45c8aded0ede7506b1344ba20a9bcdb7ddf3`
  - `COSM-BRG-ECO main`: `3c132da874384fea4693bdaa204fd0429184895d`
- **最終Releaseバイナリ**:
  - パス: `MemLib2AI/target/release/mla`
  - サイズ: `35,804,880` B
  - SHA-256: `af5c7b7521f24a4429530b7330c98202d0d8ab9936590129f8408b56d264a6b2`
- **旧RCバイナリ（切戻し対象参照）**:
  - SHA-256: `7be2d11617c10e78b6c9bf86e1e420fa453f2026cbba4eb032e7945b49c69879`（`35,494,248` B）

---

## 2. P0: HTTP常駐 `SemanticIndexWorker` 接続 & ADDENDUM-01（`mla.json` 外部化）

### 変更ファイル
- `MemLib2AI/src/mla/http.rs`
  - `serve_http_with_listener` 内で `load_dictionary_or_default` により `<store_root>/representations/semantic-index/dictionary.json`（存在時のみ読込、不在時は空の `"default"` 読取専用辞書）を初期化し、`SemanticIndexWorker` を自動起動（`poll_interval = 200ms`）。
  - 正常終了時は `Drop` 経由で `SemanticIndexWorker::stop()` を実行。Worker 側障害で原本登録・取得・Verify を停止させない。
  - 正式 `TagPair` 採番・Authority ABI の推測実装は行っていない。
- `MemLib2AI/src/semantic_tagger.rs`
  - `IndexPublishLock`（`.index-publish.lock`、`flock`）を追加し、`verify_lease → save_warm_snapshot → mark_indexed_fenced` を排他化（ロック順序は `IndexPublishLock → IndexQueueLock` に固定）。
  - `load_dictionary_or_default` を追加。
- `MemLib2AI/src/mla/config.rs` / `MemLib2AI/src/bin/mla.rs` / `MemLib2AI/mla.json`
  - `NetworkConfig { bind_address: "0.0.0.0", port: 18000 }` を導入し、`mla.json` を新設。
  - 優先順位を厳密化: **1. CLI（`--bind` / `--bind-address` / `--port`） > 2. `MLA_HTTP_BIND` > 3. JSON（`network.*` または互換 `http_bind`） > 4. 内部初期値（`0.0.0.0:18000`）**。
  - 不正IP・ポート0・不正文字列は暗黙代替せず明示的エラー返却。
  - 既存 `mla-config.json`（`http_bind`）との後方互換性を維持。
- `MemLib2AI/tests/rc_final_connect_001_tests.rs`
  - ADDENDUM-01 初期値・優先順位・互換性・不正値拒否、および辞書読込の4テストを追加。

---

## 3. P1: 実HTTP最終受入（隔離Releaseサービス）

一時ディレクトリと空きポートで `target/release/mla mcp-http --root <store> --config <mla.json>` を実起動し、実HTTP MCPクライアントから検証しました。

| 検証項目 | 結果 | 実測詳細 |
|---|---|---|
| 本番 `/health`（試験前/後） | PASS | `200 {"status":"ok"}` |
| 隔離 `/health`（localhost） | PASS | `200 {"status":"ok"}` |
| `0.0.0.0` 待受・LAN側到達 | PASS | `lan_health_reachable: true`（IPは非記載） |
| 認証なし接続拒否 | PASS | HTTP `401` |
| ポート競合時の明示的エラー | PASS | 終了コード `2`（`Address already in use`） |
| `initialize` / `tools/list` | PASS | `mla-mcp-api-v1` / **16 tools** |
| `mla_capabilities`（倫理原典非強要） | PASS | `ethics.existence-symbiosis.rev2` `2.0.0`、`required_for_connection: false`、`required_for_usage: false` |
| `mla_register`（1x1 PNG Base64埋込MD） | PASS | 成功 |
| **常駐Worker自動索引・Warm自動生成** | **PASS** | **`100.1 ms`** で `snapshot.json.zst`（`564 B`）・`snapshot.rev`（`70 B`）を自動生成 |
| `mla_search(semantic_tags)` 1回目（Warm→Hot） | PASS | `cache_tier: "warm"`, `count: 1`, `dictionary_version: "rc-final-dict-v1"`, **`0.781 ms`** |
| `mla_search(semantic_tags)` 2回目（Hot） | PASS | `0.486 ms`、同一結果返却 |
| `mla_read` 既定（ポインタ化） | PASS | `view: "pointerized"`、Base64非含有・ポインタあり |
| `mla_read` 明示RAW部分取得（0..16B） | PASS | バイト完全一致 |
| `mla_verify` | PASS | `verified: true` |
| 大容量分割登録（`begin`/`chunk`/`commit`） | PASS | `status: "committed"` |
| 停止→バックアップ複製→再起動検証 | PASS | `mla_verify: true`、`semantic_tags` 検索成功 |

---

## 4. P2 / P3: 全回帰・100MiB/1GiB・Clippy・Release・Glimmerレビュー

| 検証項目 | 結果 | 詳細 |
|---|---|---|
| Rust 全回帰（`--lib --bins` + `--tests` + `--release` stress） | **PASS** | **58スイート / 214 passed / 0 failed** |
| `large_ingest_100mib_tests`（release） | **PASS** | `1 passed; 0 failed`（`2.58s`） |
| `large_ingest_1gib_tests`（release） | **PASS** | `1 passed; 0 failed`（`7.91s`） |
| `cargo clippy --lib --bins` | **PASS** | 0 errors |
| `cargo build --release` | **PASS** | `10.73s`（新SHA-256固定済み） |
| Python `ethics-bootstrap/tests` | **PASS** | **24 tests OK**（`0.867s`） |
| Python `semantic-search/tests` | **PASS** | **1011 tests OK**（`0.065s`） |
| Glimmer独立レビュー | 未完了（タイムアウト） | `/healthcheck` は `ok` だったが、`git diff src/` レビュー呼出が `120s` 超過のため中断。 |

---

## 5. 本番導入・切戻し手順（ADMIN承認後のみ実施）

既存稼働 `systemd --user` ユニット:
- `mla-mcp.service`（MemLib2AI MCP HTTP Daemon）
- `cloudflared-mla.service`（Cloudflared tunnel for MLA MCP）

### 導入手順（現行 18130 ポート維持）
1. 現行バイナリ・設定・データディレクトリのバックアップを取得し SHA-256 を記録。
2. `mla-mcp.service`・`cloudflared-mla.service`・Chromeアドオン等の接続先設定（`18130` 維持か `18000` 移行か）を照合。
3. 新RCバイナリ `target/release/mla`（SHA-256 `af5c7b7521f24a4429530b7330c98202d0d8ab9936590129f8408b56d264a6b2`）へアトミック置換。
4. `systemctl --user restart mla-mcp.service` 実行後、`/health`・`tools/list`（16）・既存記憶 `mla_verify`・`mla_read`・`cloudflared-mla.service` 疎通を確認。

### 切戻し手順
1. 手順1の旧バイナリ（および必要に応じバックアップ）を復元。
2. `systemctl --user restart mla-mcp.service`。
3. `/health` と既存記憶 `mla_verify` の一致を確認。

---

## 6. 残存事項

1. 本番切替可否（`18130` 維持 / `mla.json` `0.0.0.0:18000` 移行タイミング）の ADMIN 決裁。
2. Glimmer 独立レビューが `120s` タイムアウトで未完了（必要に応じ別タイミングで再実施）。
3. 本番記憶データの実コピー一括互換性試験は、本番ストアのパス/バックアップ手順を ADMIN 指定のもと切替前に実施可能（本工程では本番ストアへのアクセス自体を控えて未実施）。
4. `COSM-OS/DB Authority` ABI、倫理評価閾値、禁書庫仕様、Windows/WSL2 対応は後続工程。
