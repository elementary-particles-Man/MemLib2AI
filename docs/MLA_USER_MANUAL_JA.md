# MemoryLibrary2AI (MLA) 正式利用マニュアル（日本語版）

- **版数**: 1.0（`MLA-USER-MANUAL-001` / 2026-12-30）
- **対象実装**: `memlib2ai-core` v0.1.0（本番稼働 RC Commit `439a13a533089f1ed6a82c60e55e91baef8cee38` / バイナリ SHA-256 `af5c7b7521f24a4429530b7330c98202d0d8ab9936590129f8408b56d264a6b2`）
- **API / MCP**: `mla-mcp-api-v1` / 16 ツール
- **関連文書**: [Quick Start](MLA_QUICK_START.md) / [AI利用規約](MLA_AI_USAGE_GUIDE.md) / [MCP APIリファレンス](MLA_MCP_API_REFERENCE.md) / [英語版](MLA_USER_MANUAL_EN.md)

---

## 第1章：MLAとは

**MLA（MemoryLibrary2AI）** は、決定論的 Rust コアによる **AI 向け外部記憶基盤** です。

- **目的**: 設計書・報告書・会話記録・メディア資料を SHA-256 コンテンツアドレス可能な不変原本として保存し、複数 AI 間で安全に共有・継承する。
- **原本と派生データの分離**: 原本バイト列（`sources/`）を正本とし、ポインタ化 Markdown・圧縮メディア・意味論索引（Hot/Warm）はすべて破棄・再生成可能な派生データとして管理する。
- **保証する事項**:
  - 原本 SHA-256 完全性、`source_generation` 検証、不変登録
  - 論理忘却（Tombstone）による検索・再登録・再構築時の非復活
  - Bearer 認証および `AuthContext.allowed_scopes` による scope 境界
  - 決定論的意味論集合索引（AND / OR / DIFF、ページネーション）
- **保証しない事項**:
  - LLM による意味解釈・自動要約・回答生成（MLA コアは LLM 非依存）
  - 物理ストレージ破壊時の自動バックアップ復旧
  - 未確定仕様（Authority ABI・倫理評価閾値・禁書庫）
- **ライセンス**: リポジトリ `LICENSE` は **MITNC-1.0（`LicenseRef-MITNC-1.0`）**。なお `Cargo.toml` の `license` フィールドには `MIT` が記載されている（差異は将来整理対象）。

## 第2章：導入

- **対応OS**: Linux（本番検証済み: Linux x86_64）。Windows ネイティブ版の追加開発は対象外。WSL2 利用は理論上可能だが **実機未検証**。
- **依存**: Rust 2021 edition / Cargo。外部クレートは `serde`, `serde_json`, `sha2`, `zstd`, `daachorse`, `fst`, `constriction`, `sbits`。
- **メディア圧縮用外部プログラム（任意・実機確認済み）**: `avifenc`, `ffmpeg`/`ffprobe`, `gs` (Ghostscript), `magick` (ImageMagick)。未導入時は Passthrough または可逆保存へフォールバック。
- **ビルド手順**:
  ```bash
  git clone https://github.com/elementary-particles-Man/MemLib2AI.git
  cd MemLib2AI
  cargo build --release
  ```
  生成バイナリ: `target/release/mla`
- **初回起動**:
  ```bash
  export MLA_HTTP_TOKEN="$(openssl rand -hex 32)"
  ./target/release/mla mcp-http --config ./mla.json
  ```
- **systemd ユーザーサービス常駐化例（`~/.config/systemd/user/mla-mcp.service`）**:
  ```ini
  [Unit]
  Description=MemLib2AI MCP HTTP Daemon
  After=network-online.target

  [Service]
  WorkingDirectory=/path/to/MemLib2AI
  EnvironmentFile=%h/.config/mla/mla-mcp.env
  ExecStart=/path/to/MemLib2AI/target/release/mla mcp-http --config /path/to/mla.json
  Restart=on-failure
  RestartSec=3

  [Install]
  WantedBy=default.target
  ```
  ※ `~/.config/mla/mla-mcp.env` には `MLA_HTTP_TOKEN=<token>` のみを格納し、`chmod 600` で保護する。

## 第3章：設定ファイル（`mla.json`）

標準ネットワーク設定:

```json
{
  "config_version": 1,
  "root": "/path/to/MemoryLibrary",
  "network": {
    "bind_address": "0.0.0.0",
    "port": 18000
  },
  "bearer_token_env": "MLA_HTTP_TOKEN",
  "max_request_bytes": 4194304,
  "timeout_secs": 604800,
  "max_concurrent_conns": 64
}
```

| キー | 型 | 初期値 | 意味 |
|---|---|---|---|
| `config_version` | integer | `1` | 設定スキーマ版数 |
| `root` | string | `"MemoryLibrary"` | 記憶ストアのルートパス |
| `network.bind_address` | string | `"0.0.0.0"` | 待受 IP アドレス（localhost 限定時は `"127.0.0.1"`） |
| `network.port` | integer | `18000` | 待受ポート番号（`1..=65535`、`0` はエラー） |
| `http_bind` | string (任意) | なし | 旧 `mla-config.json` との互換フィールド |
| `bearer_token_env` | string | `"MLA_HTTP_TOKEN"` | Bearer トークンを読み込む環境変数名 |
| `max_request_bytes` | integer | `4194304` | HTTP リクエスト本文上限（バイト） |
| `timeout_secs` | integer | `604800` | ソケット読込/書込タイムアウト（秒） |
| `max_concurrent_conns` | integer | `64` | 同時接続数上限（超過時 HTTP `503`） |

- **設定優先順位**: **1. CLI（`--bind` / `--bind-address` / `--port`） > 2. 環境変数（`MLA_HTTP_BIND`） > 3. JSON 設定（`network` または互換 `http_bind`） > 4. 内部初期値（`0.0.0.0:18000`）**。
- **不正値の扱い**: 不正 IP・ポート `0`・不正文字列は暗黙に代替せず、明示的なエラーで起動失敗する。
- **LAN共有と認証**: `0.0.0.0` 待受時も `/health` を除く全エンドポイントで Bearer 認証必須。信頼できないネットワーク経由では TLS（リバースプロキシ / Cloudflare Tunnel 等）を使用する。設定変更後はサービス再起動が必要。

## 第4章：AIとの接続

- **HTTP MCP Endpoint**: `POST http://<host>:18000/mcp`（JSON-RPC 2.0、`Authorization: Bearer <token>`）
- **ヘルスチェック**: `GET http://<host>:18000/health` → `{"status":"ok"}`（認証不要）
- **接続手順**: `initialize` → `tools/list`（16ツール確認）→ `mla_capabilities`（`ethics_bootstrap` 確認）
- **ローカル AI 接続**: `http://127.0.0.1:18000/mcp` または LAN IP 経由で接続。複数 AI からの同時アクセスは `flock` および `max_concurrent_conns` で保護。
- **外部 AI 接続（Cloudflare Tunnel 例）**:
  ```bash
  cloudflared tunnel --no-autoupdate --url http://127.0.0.1:18000
  ```
  > **注意**: Quick Tunnel（`trycloudflare.com`）はサービス再起動のたびに URL が変わる。固定 URL が必要な場合は Named Tunnel を利用する（外部サービスの UI 仕様変更は各自最新公式ドキュメントを確認すること）。

## 第5章：倫理原典と利用開始

`mla_capabilities` は `ethics_bootstrap` を返す:

- `canon_id`: `ethics.existence-symbiosis.rev2`
- `canon_version`: `2.0.0`
- `sha256`: `46a4185f869b66ab246012d357f8813f14fba789c4038480f9f5b3f920ed6673`
- `size_bytes`: `3892`
- `adoption_policy.default_state`: `UNDECLARED`
- `adoption_policy.required_for_connection`: **`false`**
- `adoption_policy.required_for_usage`: **`false`**

AI 利用開始時に原典の取得・RAW/SHA-256 照合・提示を行い理解を求めるが、**採用・同意は強要しない**。

## 第6章：記憶の登録

- **ツール**: `mla_register`（必須: `path`、本文は `content_utf8` または `content_base64` のいずれか）
- **推奨指定**: `expected_sha256`, `scope_id`, `memory_id`, `storage_mode`（`auto` / `legacy` / `chunk_pool`）
- **不変・重複契約**:
  - 同一 `(scope_id, memory_id)` + 同一内容 → 冪等成功（忘却済み時は `FORBIDDEN`）
  - 同一 `(scope_id, memory_id)` + 異内容 → **`MemoryIdConflict`** で拒否
  - 異なる `memory_id` または未指定で同 `path` → 新世代・別 SHA として履歴保持
- **登録完了確認**: `mla_register` → `mla_inspect(source_sha256=...)` → `mla_read(sha=..., resolution="RAW", ...)` → `mla_verify(sha=..., expected_generation=...)`

## 第7章：大容量ファイル登録

1. `mla_register_begin`（`path`, `total_bytes`, `expected_sha256`, 任意 `chunk_size_bytes`, `scope_id`, `memory_id`）→ `upload_id` 取得
2. `mla_register_chunk`（`upload_id`, `chunk_index`, `content_base64`）を全チャンク送信（冪等）
3. `mla_register_status`（`upload_id`）で受信状況を確認（中断後の再開に利用）
4. `mla_register_commit`（`upload_id`）で全体 SHA-256 照合・確定登録
5. 不要・失敗時は `mla_register_abort`（`upload_id`）で破棄

**実測値（Release ビルド）**: `large_ingest_100mib_tests` PASS（`2.58s`）、`large_ingest_1gib_tests` PASS（`7.91s`）。

## 第8章：メディア管理

- Markdown 登録時に Base64 / Data URI 埋め込みバイナリを自動分離し、ポインタ化 Markdown を派生表現として生成。
- 形式別方針: 画像（AVIF / 図面可逆）、PDF（構造維持最適化）、動画（AV1系）、音声（Opus等）、圧縮済み（Passthrough）。圧縮でサイズが増える場合は Passthrough。
- `mla_read` 既定は `view: "pointerized"`（Base64 本体を含まず転送量を削減）。原本が必要な場合は `resolution: "RAW"`, `view: "raw"` を明示指定。
- **注意**: 転送量削減と物理ストレージ容量削減は別指標として扱う。復元メタは zstd 圧縮単体読込（`2,708 B → 578 B` 実測）。

## 第9章：記憶検索

- **全文検索**: `mla_search(mode="fulltext", sha=..., needle_utf8=..., cursor=..., limit=...)`
- **意味論集合検索**:
  ```json
  {
    "mode": "semantic_tags",
    "scope_id": "default",
    "include_all": [{"group_id": 1, "tag_id": 100}],
    "include_any": [],
    "exclude": [{"group_id": 60, "tag_id": 603}],
    "limit": 25,
    "cursor": 0
  }
  ```
- `include_all` (AND) / `include_any` (OR) / `exclude` (DIFF) に対応。`next_cursor` が `null` になるまでページネーションして全件取得する。
- **検索完全性160ケース試験結果（`MLA-SEARCH-COMPLETENESS-001`）**: 274 文書コーパス（最大ヒット件数 120 件）、8 カテゴリ × 20 ケース = **160 / 160 PASS（100.0%）**、FP **0** / FN **0** / 重複 **0** / 不正原本参照 **0**。

## 第10章：意味論辞書の管理

- **保存位置**: `<store_root>/representations/semantic-index/dictionary.json`
- **JSON スキーマ**:
  ```json
  {
    "version": "dict-v1",
    "labels_to_tag": {
      "cosm": { "group_id": 1, "tag_id": 100 },
      "記憶基盤": { "group_id": 60, "tag_id": 601 }
    }
  }
  ```
- 正規化規則（`COSM-TAGG` 準拠）: Unicode 空白・`_`・`-` を単一 `' '` へ畳み込み、Unicode `to_lowercase()` を適用。日本語・複合語・記号を保持。
- 候補分離: `ConfirmedObservation` / `StatisticalCandidate` / `UnresolvedCandidate` および `SpanKind`（`Content` / `Role`）。
- 現行実装は読取専用辞書投影のみを扱う。**正式 `TagPair` 採番および `COSM-OS/DB Authority` ABI 接続は将来工程**。

## 第11章：自動索引と内部動作

- `mla mcp-http` 起動時に `SemanticIndexWorker` が自動起動し、`IndexJobQueue` をポーリング消費（`200ms`）。
- 公開排他: `IndexPublishLock`（`.index-publish.lock`）→ `IndexQueueLock` の順序で `flock` 保護。
- 格納形式: zstd 圧縮 `snapshot.json.zst` と世代検証トークン `snapshot.rev`。
- Hot / Warm / Rebuild: 初回検索は Warm ロード（Hot 展開）、2 回目以降は `snapshot.rev` による O(1) Hot ヒット。
- 索引未生成時は `NOT_FOUND: semantic index unavailable: warm snapshot not found` を返す。Worker 障害時でも原本登録・取得・Verify は継続可能。

## 第12章：原本取得と整合性検証

- `mla_read`: `resolution`（`RAW` / `R0`..`R3`）、`view`（`pointerized` / `raw`）、`output_format`（`auto` / `utf8` / `base64` / `bytes`）を分離。
  - `output_format: "utf8"`（または `"auto"` のテキスト判定時）は `content_utf8` を返却し、文字境界分断を `requested_start`/`requested_end`/`start`/`end`/`next_start`/`partial` で調整・明示する（不正UTF-8は明示エラー）。
  - `output_format` 未指定の明示 `RAW` は後方互換のため `bytes` 配列を返却。
  - `view: "pointerized"` で派生表現が未生成の場合は原本へフォールバックし、`requested_view` / `effective_view` / `fallback_reason` を明示する。
- `mla_read_many`: 複数範囲を一括取得（`output_format` 対応）。`status: "partial"` の場合は未取得範囲あり。
- `mla_inspect`: 正規引数は `sha`（`source_sha256` は互換エイリアス）。
- `mla_verify`: `sha` と `expected_generation`（または `source_generation`）を照合し、`verified: true/false` を返却。
- `receipt`: `sha`, `source_generation`, `byte_len`, `payload_sha256` を返却。`verified: false` や Generation 不一致時は処理を停止し、原因を確認・報告する。

## 第13章：忘却と記憶管理

- 論理忘却は Tombstone として記録され、検索・取得・同一内容再登録（`FORBIDDEN`）・索引再構築での復活を阻止する。
- Worker は忘却済みジョブを終端状態 `SkippedForgotten` として処理し、無限リトライを行わない。
- 論理忘却は物理消去とは区別される（既存原本の無断物理削除は禁止）。

## 第14章：AIによる日常利用

詳細は [MLA_AI_USAGE_GUIDE.md](MLA_AI_USAGE_GUIDE.md) を参照。要点:
1. セッション開始時に `mla_capabilities`（倫理原典・非強要）→ `mla_status` を確認。
2. 検索は `next_cursor == null` まで全件取得。
3. `mla_read` の部分取得を全文読了と誤認しない。
4. 登録後は `mla_inspect` → `mla_read(RAW)` → `mla_verify` で検証。
5. 取得不能・未確認事項・考察と原本を明確に分離して報告。

## 第15章：運用・保守

- サービス操作: `systemctl --user status|start|stop|restart mla-mcp.service`
- ログ確認: `journalctl --user -u mla-mcp.service -n 100 --no-pager`
- バックアップ: サービス停止中に `/proc/<PID>/exe`、設定 `mla.json`、ユニットファイル、ストアディレクトリを整合コピー。
- 切戻し: 旧バイナリ・旧設定・旧ユニットを復元して再起動。**切替後に追加された原本を失う無条件ストア上書きは禁止**。

## 第16章：トラブルシューティング

| 症状 | 主な確認項目 / 対処 |
|---|---|
| 接続不能 | `systemctl --user is-active mla-mcp.service`、`mla.json` の `bind_address`/`port` |
| HTTP `401` | `Authorization: Bearer <token>` と `MLA_HTTP_TOKEN` 一致確認 |
| ポート競合 (`exit 2`) | `ss -tlnp \| grep 18000` で既存プロセス確認 |
| Tunnel URL 不通 | Quick Tunnel 再起動による URL 変更を確認し、`journalctl --user -u cloudflared-mla.service` を参照 |
| `warm snapshot not found` | 辞書配置・対象文書が `.md` 登録済みか、Worker 完了待ちかを確認 |
| `INVALID_INPUT` | `mla_inspect` は `source_sha256`、他ツールは `sha`、`mla_register` は `path` を確認 |
| `MemoryIdConflict` | 同一 `(scope_id, memory_id)` への異内容上書き。新 `memory_id` を使用 |
| 大容量登録中断 | `mla_register_status` で未送信チャンクを確認し再送、不要なら `mla_register_abort` |

## 第17章：実測性能・検証実績

| 項目 | 結果 | 備考 |
|---|---|---|
| Rust 全回帰 | **58スイート / 214 passed / 0 failed** | `large_ingest_100mib`/`1gib` 含む |
| `100MiB` / `1GiB` 登録（Release） | PASS（`2.58s` / `7.91s`） | ストリーミング RSS 有界 |
| Python `ethics-bootstrap` / `semantic-search` | **24 OK** / **1,011 OK** | 合計 **1,035 OK** |
| 検索完全性（`ADDENDUM-02`） | **160 / 160 PASS（100.0%）** | 274文書、最大ヒット120件、0 FP/FN/dup/bad ref |
| Worker 自動 Warm 生成（隔離HTTP） | **`100.1 ms`** | `snapshot.json.zst` `564 B` / `snapshot.rev` `70 B` |
| `semantic_tags` 応答（隔離HTTP） | Warm `0.781 ms` → Hot `0.486 ms` | `mla_search` 実HTTP計測 |
| 実 COSM 42文書 Warm 索引 | `201,014 B` → `9,181 B`（zstd） | `MLA-SEMANTIC-INDEX-006` 実測 |
| 本番非破壊コピー互換性 | **25 / 25** Verify & RAW Read | 全 397 sources 中のサンプル検証 |
| **残存検証事項** | Glimmer 独立レビュー `120s` タイムアウト未完了 / 検索完全性最大ヒット120件 / 本番互換性はサンプル25件検証 | 正確性境界として記録 |

## 第18章：現行仕様の境界

以下は **未実装または後続工程** であり、現行機能には含まれません:
- `COSM-OS/DB Authority` ABI（正式 `TagPair` 採番連携）
- 倫理評価閾値・禁書庫の具体的判定仕様
- Windows ネイティブ版の追加開発 / WSL2 実機検証
- 本番環境における固定ドメイン Named Cloudflare Tunnel（現行は Quick Tunnel）
