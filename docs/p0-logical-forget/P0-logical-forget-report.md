# MLA-P0-LOGICAL-FORGET 実装・検証・承継レポート

- **基準ブランチ / Commit**: `main @ a3e5231b67755c0d08798c5234b264b57f22537e`
- **作業ブランチ**: `work/mla-p0-logical-forget`（`main` 未変更、本番データ移行・サービス再起動ゼロ）
- **新規コンパイル時依存 / AI 依存**: ゼロ
- **性格**: P0 の技術的近似解の検証結果（哲学的正解の確定・DR 提案 R の一括採用・P1 以降の確定ではない）。

---

## 1. 承継記録の区別保持（ADD-04）

- **Helium × Glimmer 合意案原本**:
  - `scope_id: Some(s)` → 既存 `scopes/<scope_id>/tombstones/<memory_id>.json`（別 scope 間の同名衝突を完全防止）。
  - `scope_id: None` → 新規 `forgotten/memories/<memory_id>.json`（CR7-04 / MOPT-07 残存課題の最小解消）。
  - 統一 Tombstone スキーマ（新規書込時 `contract_version: 1`, `state: "forgotten"`, `input_sha256`/`storage_backend` 任意）。
  - Glimmer の「保存すれば必ず誰かが意味を引き受けてくれる」という綺麗事への警告・Doulia の視点・非数値性原則を保持。
- **ADMIN 補足条件（2026-12-22 GO WITH ADDENDUM）**:
  - **ADD-01（ロールバック契約）**: 未採用・未運用段階のブランチ破棄は可。**採用・運用開始後は `forgotten/memories/` 参照分岐のみの revert を禁止**し、旧版退避で忘却済み記憶の非再公開・非再登録・非再生成を保証できない場合は **`BLOCKED`** とする。
  - **ADD-02（全参照経路監査）**: `search` / `children` / `inspect` / `read_many` / `R0-R3` / `RAW` / `verify` を含む全経路で論理忘却の迂回を排除。
  - **ADD-03（認可契約）**: unscoped は無認可を意味しない。`forget_memory_unscoped_authorized()` で既存認可契約（`allowed_scopes` が `"*"` または対象 `source_sha256` を許可）を維持。
  - **ADD-04（承継記録）**: 合意案・ADMIN 補足・実装結果・検証結果を区別保持し、異論・未解決命題を削除しない。

---

## 2. 実装結果

| ファイル | 変更内容 |
|---|---|
| `src/source.rs` | `is_safe_memory_id()`, `is_unscoped_memory_forgotten()`, `is_record_forgotten()`, `unscoped_memory_tombstone_path()`, `forget_memory_unscoped()`, `forget_memory_unscoped_authorized()`（ADD-03）を追加。`forget_memory()` の `legacy scoped` 書込にも `contract_version: 1`, `state: "forgotten"` を付与。`source_for_record()`, `read_byte_range()`, `register_bytes_legacy_with_scope()` で `forgotten/memories/<memory_id>.json` を一貫参照。 |
| `src/chunk_pool.rs` | `forget_logical_unlocked()` の新規 Tombstone 書込に `contract_version: 1`, `state: "forgotten"` を付与（既存欠落互換維持）。 |
| `src/mla/mod.rs` | `resolve_authorized_record()`（ADD-02）で `store.is_record_forgotten(&rec)` を統一検証し、`mla_inspect` / `mla_search` / `mla_children` / `mla_read` (`R0..=R3`/`RAW`) / `mla_read_many` / `mla_verify` 全経路で忘却済み論理記憶を `FORBIDDEN` で遮断。 |
| `src/mla/discovery.rs` | `mla_status` / `mla_list_sources` / `mla_find_sources` を `store.is_record_forgotten(r)` に統一。 |
| `tests/mla_p0_logical_forget_tests.rs` | 新規 2 試験（全 MCP 経路・統一スキーマ・兄弟記憶生存・同名 cross-scope 非衝突・再登録拒否・`sources.idx` 欠損/破損再構築非復活・ADD-03 認可拒否・パストラバーサル拒否）。 |

---

## 3. 検証結果

- **`cargo build --release`**: **警告 0 件・エラー 0 件**
- **`cargo test --release`**: **112 passed / 0 failed / 2 ignored**（既存 110 試験完全維持 + 新規 P0 2 試験全 PASS）
- **ADD-02 全経路確認**（`p0_unscoped_logical_forget_all_mcp_paths_and_index_rebuild`, `p0_add03_authorized_unscoped_forget_and_path_traversal_rejection`）:
  - 忘却済み unscoped `memory_id`: `mla_status` / `mla_list_sources` / `mla_find_sources` から除外、`mla_inspect` / `mla_search` / `mla_children` / `mla_read (R0, R1, R2, R3, RAW)` / `mla_read_many` / `mla_verify` 全件 `FORBIDDEN`、再登録拒否、既存 open ハンドル読取拒否、`sources.idx` 再構築非復活。
  - 同一 SHA 兄弟 unscoped 記憶、および同一 `memory_id` を持つ別 `scope_id`（`pj-a`）記憶はすべて生存・RAW SHA 一致。
- **ADD-03 認可確認**: 他スコープ制限トークンでの `forget_memory_unscoped_authorized()` を拒否し、Tombstone 非生成を確認。パストラバーサル（`../escape`, `a/b`, 空）を拒否。
- **非 Unix 実機排他検証**: **`BLOCKED`**（Linux x86_64 ホスト上のみのため未実行）。
- **Glimmer 差分監査**: `task-1219` 実行中。

---

## 4. 未解決・P1 以降へ明示分離（`OPEN`）

- **P1-01〜06**: `suppressed` / `dormant` / `detached` 状態遷移・三軸分離（自己帰属 / アクセス / 再導入）
- **P1-07〜09**: 通常想起系と保全・監査系の二平面分離、通常 API からの忘却存在通知隠蔽
- **P1-10**: 派生データ・AI 生成物経由の復活防止
- **P2-10**: Doulia（ケアする者をケアする仕組み）
- **P∞**: 記憶・忘却・幸福・一回性・本人不在時の封緘保全と無断保存の対立
