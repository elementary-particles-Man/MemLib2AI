# MLA-RC-ACCEPTANCE-001 — 本番導入最終受入 完了報告書

- **作成日**: 2026-12-30
- **ステータス**: `ACCEPTANCE_COMPLETED_WITH_OPEN_ITEMS`（ADMIN本番切替判断待ち）
- **対象リポジトリ**: `MemLib2AI` / `COSM-BRG-ECO`（`COSM-Relay` / `COSM-TAGG` 本体は未変更）
- **本番サービス保護**: `http://127.0.0.1:18130` 停止・再起動・切替・データ移行は未実施（受入試験前後とも `/health` は `200 {"status":"ok"}`）

---

## 1. RC固定情報

- **当初ベース**:
  - `MemLib2AI main`: `f5d068ce90d15205b171b72cd22c55d9cd0b4cf0`
  - `COSM-BRG-ECO main`: `5109d4a725a0a09ea6e8ff84832b0f104f8bb337`
- **P0是正（RC再固定）**:
  - `tests/mla_contract_001_tests.rs` の `mla_search` スキーマ検証を、`MLA-SEMANTIC-INDEX-004` で追加された `mode: "semantic_tags"` と従来の `fulltext` 双方を検証する契約へ整合（プロダクトコード変更なし）。
- **最終Releaseバイナリ**:
  - パス: `MemLib2AI/target/release/mla`
  - サイズ: `35,494,248` B
  - SHA-256: `7be2d11617c10e78b6c9bf86e1e420fa453f2026cbba4eb032e7945b49c69879`
  - 旧RC（`contract_001` 是正前）SHA-256: `4917a9bf1c88a25b95a7d0d6da7bc2025a9e1e674d3260312c4436cc7946ae37`（`35,494,120` B）

---

## 2. P0: 全回帰試験・Clippy・Releaseビルド結果

| 検証項目 | 結果 | 備考 |
|---|---|---|
| `cargo test --lib --bins --no-fail-fast` | PASS | 全件成功 |
| `cargo test --tests --no-fail-fast -- --skip 1gib --skip 100mib` | 1件FAIL → 是正後PASS | `mla_contract_001_tests::contract_001_schemas_match_runtime` を修正し、`cargo test --test mla_contract_001_tests` で **2 passed; 0 failed**（0.00s） |
| `cargo clippy` | PASS | 0 errors（2.65s） |
| `cargo build --release` | PASS | 10.27s（新SHA-256固定済み） |
| Python `ethics-bootstrap` | PASS | **24 tests OK**（0.852s） |
| Python `semantic-search` | PASS | **1011 tests OK**（0.056s） |

> 備考: `1gib` / `100mib` を含む超大容量ストレス試験は `--skip` により本回帰から除外しています。

---

## 3. P1: 隔離HTTP MCP実起動・受入試験結果

本番とは独立した一時ディレクトリ（`--root <tmp>/store`）と空きポート（`MLA_HTTP_BIND=127.0.0.1:<free_port>`、一時トークン `MLA_HTTP_TOKEN`）で `target/release/mla mcp-http` を実起動し、実HTTP JSON-RPC MCPクライアントから以下を検証しました。

| 検証項目 | 区分 | 結果 | 実測詳細 |
|---|---|---|---|
| 本番 `/health`（試験前） | 実HTTP | PASS | `200 {"status":"ok"}` |
| 隔離 `/health` | 実HTTP | PASS | `200 {"status":"ok"}` |
| `initialize` | 実HTTP MCP | PASS | `serverInfo: {"name":"MLA","version":"mla-mcp-api-v1"}` |
| `tools/list` | 実HTTP MCP | PASS | **16 tools**（`mla_capabilities` ～ `mla_register_abort`） |
| `mla_capabilities` / `ethics_bootstrap` | 実HTTP MCP | PASS | `canon_id: ethics.existence-symbiosis.rev2`、`canon_version: 2.0.0`、`sha256: 46a4185f869b66ab246012d357f8813f14fba789c4038480f9f5b3f920ed6673`、`size_bytes: 3892`、`required_for_connection: false`、`required_for_usage: false`（非強要を確認） |
| `mla_register`（1x1 PNG Base64埋込MD） | 実HTTP MCP | PASS | `memory_id: mem-rc-001`、`source_generation: original:69e3d30c...:1656` |
| `mla_read`（既定ビュー） | 実HTTP MCP | PASS | `view: "pointerized"`、`contains_b64: false`、`contains_pointer: true` |
| `mla_read`（明示RAW部分取得 0..16B） | 実HTTP MCP | PASS | `resolution: "RAW"`, `view: "raw"`, `raw_bytes_match: true` |
| `mla_verify` | 実HTTP MCP | PASS | `verified: true`（`actual_generation == expected_generation`） |
| `mla_register_begin` / `chunk` / `status` / `commit` | 実HTTP MCP | PASS | `2,500 B`、`chunk_size_bytes: 1048576`、`status: "committed"`、`source_generation: original:25f1fc08...:20000` |
| `mla_search(mode="fulltext")` | 実HTTP MCP | PASS | `match_count: 1` |
| `mla_search(mode="semantic_tags")`（空条件拒否） | 実HTTP MCP | PASS | `INVALID_INPUT` 明示拒否 |
| `mla_search(mode="semantic_tags")`（不正 `group_id` 拒否） | 実HTTP MCP | PASS | `INVALID_INPUT: group_id must be unsigned integer` |
| `mla_search(mode="semantic_tags")`（索引未生成時） | 実HTTP MCP | PASS（契約通り） | `NOT_FOUND: semantic index unavailable: warm snapshot not found` |
| 本番 `/health`（試験後） | 実HTTP | PASS | `200 {"status":"ok"}` |

### 内部関数・統合テストと実HTTP MCPの区別

以下は `MemLib2AI` の Rust 統合テスト（`semantic_index_005_tests` / `semantic_index_006_tests` 等）で検証済みの項目であり、**今回の実HTTP MCP単体起動では直接実行していない項目**です。

- `SemanticIndexWorker` の自動起動・ジョブ消費・辞書更新再分類・忘却終端処理（`SkippedForgotten` / `FailedPermanent`）
  - 現行 `mla mcp-http` バイナリは `SemanticIndexWorker` を常駐起動せず、Warmスナップショットが存在しない場合は `NOT_FOUND` を返す。
- Hot/Warm遷移（`snapshot.rev` 73B 検証による O(1) Hotキャッシュヒット）
- 論理忘却後の再索引・再起動での非復活確認

---

## 4. P2: 公開整合性確認

Rust統合テスト（`MLA-SEMANTIC-INDEX-006` 時点の検証成果を本RCソース上で維持）による確認事項:

- `verify_lease` により旧leaseによるWarm索引公開を防止。
- `snapshot.json.zst` と `snapshot.rev` の分離公開により、公開途中障害時の整合性検証・再構築経路へ接続。
- 破損Warmファイルを空索引で無条件上書きしない保護を実装。
- 忘却済み記憶は終端状態 `SkippedForgotten` として処理され、`RetryPending` ループや再構築復活を防止。

※ 本P2の検証根拠はRust直接テスト層であり、実HTTP MCPプロセスへの複数Worker同時起動試験は未実施（残存事項に明記）。

---

## 5. P3: 既存記憶との互換性・物理格納状況

- 本番記憶データ自体への変更・削除・非可逆置換は未実施。
- 隔離ストアでの `mla_register`（1x1 PNG Base64埋込MD）における物理ファイル総量は `19 files / 6,026 B`（Manifest・派生表現含む）。
- `MLA-SEMANTIC-INDEX-006` までの実測成果を維持:
  - 復元メタ zstd 圧縮単体読込: `2,708 B` → `578 B`
  - 実COSM 42文書のWarm索引: `201,014 B` → `snapshot.json.zst` `9,181 B`
- 原本SHA-256、`source_generation`、論理パス、RAW部分取得契約、認証/scope境界、`ethics_bootstrap` の非強要契約を維持。

---

## 6. P4: 本番導入・切戻し手順と実証結果

### 隔離切戻し実証（PASS）

1. 隔離ストアへ `mla_register` 完了後、隔離 `mla mcp-http` を正常終了（`SIGTERM`）。
2. ストアディレクトリを別パス `store_backup` へ完全複製（`shutil.copytree`）。
3. `store_backup` を `--root` として別ポートで隔離 `mla mcp-http` を再起動。
4. `mla_verify` を実行し、`verified: true`（`original:69e3d30c...:1656` 完全一致）を確認。

### 本番導入手順（ADMIN承認後のみ実施）

1. 現行稼働バイナリと設定・データディレクトリのフルバックアップを取得（SHA-256記録）。
2. 現行 `systemd --user` ユニット定義を控え、新RCバイナリ `target/release/mla`（SHA-256 `7be2d11617c10e78b6c9bf86e1e420fa453f2026cbba4eb032e7945b49c69879`）を配置先へアトミック置換。
3. `systemctl --user restart <mla-service>` 後、`/health`・`tools/list`（16ツール）・既存記憶 `mla_verify`・`mla_read`（RAW/pointerized）を確認。
4. 異常時は即座に手順1の旧バイナリとバックアップへ切戻し、`systemctl --user restart` 後に `/health` と `mla_verify` を確認。

---

## 7. 残存事項一覧（Open Items）

1. **本番切替可否のADMIN承認**: 本報告をもって本番切替は未実施。ADMINのGO/NO-GO判断待ち。
2. **`mla mcp-http` への `SemanticIndexWorker` 自動起動組込**: 現行HTTPサーバー起動経路はWorkerを自動起動しないため、HTTP経由の自動索引成長・Warm生成を有効化する場合は別工程で起動フラグ/ライフサイクル接続を追加する必要がある。
3. **100MiB/1GiB大容量ストレステスト**: 本回帰では `--skip 1gib --skip 100mib` で除外。
4. **別工程スコープ**: `COSM-OS/DB Authority` ABI、倫理評価閾値、禁書庫仕様は未実装・別工程。
5. **本番記憶の非破壊コピーによる一括互換性試験**: 隔離一時ストアでの実証は完了。本番記憶スナップショットを用いた大規模コピー試験はADMIN承認後に実施可能。

---

## 8. 総合判定

- **基盤・契約・HTTP MCP主要経路・切戻し手順**: **PASS**
- **本番切替推奨**: **条件付きGO（ADMIN判断待ち）** — 現行 `mla mcp-http` の16ツール契約・メディアポインタ化・大容量分割登録・RAW/Verify・倫理ブートストラップ（非強要）・切戻しは成立。自動意味論索引Workerを本番HTTP常駐に含める場合は上記残存事項2の対応を切替前または次工程として決定されたい。
