# MLA-REFINE-MEDIA-INTEGRATION-001-FC001 技術報告書

## 1. 概要

- WORK_ID: `MLA-REFINE-MEDIA-INTEGRATION-001-FC001`
- リポジトリ: `MemLib2AI`（ブランチ `work/mla-contract-003-port`）
- ベースコミット: `e130d8ee3bc0fd0edcdf68349dc9c80b8679c089`
- 全面再設計・本番サービス停止・本番データ移行・追加機能拡大: すべてなし

## 2. 是正内容

### FC01：通常取得のポインタ化

`src/mla/retrieval.rs`:

- `mla_read` は `view` / `resolution` 未指定の通常MD取得でポインタ化MD（`view: "pointerized"`）を返却。
- 明示的 `resolution: "RAW"` / `view: "raw"` は従来通りの原本バイト完全一致契約を維持。
- `tools/list` の `mla_read` 公開スキーマに `view`（`pointerized` / `raw`）を追加し実契約を反映。
- `mla_search` は通常時（`view != "raw"`）ポインタ化MDを対象とし、分離済みBase64本体への混入・誤一致を防止。

### FC02：物理格納容量の最適化

`src/media_integration.rs`:

- 一律 `retain_original: true` を廃止し、`PreservationPolicy` に準拠（`LosslessRequired` → `true`、`LossyAllowed` → `false`）。
- 既存原本の無断削除は行わない。
- `reconstruct_markdown_from_pointerized` と `RestorationEntry` を追加し、ポインタ化MD + 復元メタ + 分離バイナリ原本から元MDのSHA-256完全復元を実証。

同一コーパス実測比較（全Manifest・Catalog・復元メタ含む）:

| 方式 | input_md | pointerized_md | total_store |
| --- | ---: | ---: | ---: |
| 旧方式（`e130d8e`、復元メタなし） | 145,849 B | 3,240 B | 165,272 B |
| 新方式（`FC001`、論理識別ディレクトリ + 復元メタ含む） | 145,849 B | 3,240 B | 167,273 B |

差分 `+2,001 B` は `restoration` メタおよび `by-memory` 識別情報分。

形式別圧縮:

| 形式 | 変換 | 前 | 後 | ratio |
| --- | --- | ---: | ---: | ---: |
| `GeneralImage` | PNG → `Avif` | 1,627 B | 469 B | 0.288 |
| `Pdf` | `gs` → `Passthrough` | 3,077 B | 3,077 B | 1.000 |
| `Video` | MP4 → `Av1` | 12,788 B | 4,289 B | 0.335 |
| `Audio` | WAV → `Opus` | 88,278 B | 15,182 B | 0.172 |

### FC03：派生表現の論理識別

`src/media_integration.rs`:

- `logical_rep_key(scope_id, memory_id, md_sha256)` により `representations/by-memory/<sha256>-<id_hash16>/pointerized.{md,json}` へ完全分離。
- `atomic_write_bytes`（`.tmp.<pid>.<seq>` + `rename`）で並行・異常終了時の整合性を確保。
- 実機試験 `fc03_logical_representation_isolation_across_scopes_and_memories` にて以下を確認:
  - 同一MDの異なるスコープ（`scope-a` / `scope-b`）登録
  - 同一スコープ内の独立記憶（`mem-1` / `mem-2`）
  - 一方（`mem-1`）忘却後の他方（`mem-2`, `mem-b`）正常取得
  - ポインタのスコープ間混入拒否

### FC04：圧縮済み実体の取得

`src/media_integration.rs`:

- `resolve_media_pointer` は権限・scope・忘却検査後、`representations/<sha>/payload.<ext>` が存在し `stored_size_bytes <= input_size_bytes` なら最適圧縮済み実体（AVIF等）を返却。
- 圧縮未完了・失敗時は利用可能な原本実体へフォールバック。
- 圧縮前後で論理ポインタURIは完全不変。
- 明示的原本取得用に `resolve_media_pointer_raw` を分離。

### FC05：回帰試験完遂

- `tests/mla_refine_005_cr2_integration_tests.rs`（`cr2_05`）および `tests/mla_refine_005_cr4_integration_tests.rs`（`cr4_07`）の旧ツール数 `11` 固定を現行 `16` ツール契約へ整合（ツール名・スキーマ検証維持）。

検証結果:

- `cargo test --test media_integration_001_tests`: `4 passed; 0 failed`
- `cargo test --test mla_refine_005_cr2_integration_tests`: `8 passed; 0 failed`
- `cargo test --test mla_refine_005_cr4_integration_tests`: `5 passed; 0 failed`
- `cargo build --release`: PASS（7.93s）

## 3. 境界・未実施事項

- 本番MLA（`127.0.0.1:18130`）への証跡登録・既存データ一括移行は ADMIN 承認後に実施。
