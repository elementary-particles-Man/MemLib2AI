# MLA-READ-TEXT-001 — MCP読み出し表現層是正 完了報告書

- **作成日**: 2027-01-01
- **ステータス**: `COMPLETED_PENDING_PROD_SWITCH`（本番切替はADMIN確認後）
- **対象リポジトリ**: `MemLib2AI` / `COSM-BRG-ECO`（`COSM-Relay` / `COSM-TAGG` 未変更、本番サービス未停止・未変更）
- **最終Releaseバイナリ**: `MemLib2AI/target/release/mla`（`35,916,560` B / SHA-256 `736718c27b10201eb5d453a03449756ceae4c4964ab508a454407b917b48a7f3`）

---

## 1. 確定原因（現行コード精読）

1. **`pointerized` が `NOT_FOUND` を返す原因**: `src/mla/retrieval.rs` の `view == "pointerized"` 分岐が、派生表現不在時に `MlaError::not_found("pointerized markdown not available")` で即失敗していた。埋め込みメディアのない通常 Markdown では派生表現が不要なため必ず失敗していた。
2. **RAW が数値配列で返る原因**: `resolution == Resolution::Raw` および `mla_read_many` が `"bytes": bytes` を固定返却していた。
3. **UTF-8 文字境界の分断**: バイト範囲をそのまま切り出しており、文字境界調整・`next_start`・`requested_start/end` と実返却範囲の分離が存在しなかった。
4. **`mla_inspect` 引数記述の不一致**: 実装（`src/mla/discovery.rs`）では `sha` が正規引数、`source_sha256` が非推奨互換エイリアスだったが、一部ドキュメントが逆に記載していた。

---

## 2. 実装是正内容

対象: `MemLib2AI/src/mla/retrieval.rs`（MCPツール数は **16 を維持**）

- **`output_format` 新設**: `auto` / `utf8` / `base64` / `bytes`（`mla_read`・`mla_read_many` 両対応）。
  - `auto`: 厳密 UTF-8 検証（NUL バイト含有時はバイナリ扱い）により `content_utf8` または `content_base64` を返却。
  - `utf8`: 置換・正規化・CRLF/BOM 除去を一切行わない厳密 UTF-8 返却。不正バイト列・NUL・単一文字内部切り出しは理由明示の `INVALID_INPUT`。
  - `base64`: 外部クレート追加なしの純 Rust Base64 エンコーダによる `content_base64` 返却。
  - `bytes`: 既存互換用。**明示 `RAW` / `view:"raw"` で `output_format` 未指定時は `bytes` を維持**。
  - 同一応答内で `content_utf8` / `content_base64` / `bytes` を重複格納しない。
- **`pointerized` フォールバック**: 認証・scope・忘却・破損チェック通過後、派生表現不在時は原本へフォールバックし、`requested_view` / `effective_view` / `fallback_reason`（`"no_pointerized_artifact_no_embedded_media"`）を明示。
- **UTF-8 文字境界調整**: 要求範囲内の完全な文字境界へ決定論的に内側調整し、`requested_start` / `requested_end` / `start` / `end` / `next_start` / `partial` を返却。
- **Receipt 契約**: `sha`, `source_generation`, `byte_len`（実返却バイト数）, `payload_sha256`（実返却ペイロードSHA-256）を返却。

---

## 3. 新規 160 ケース受入試験（隔離Release実HTTP MCP）

機械可読結果: `MemLib2AI/docs/MLA-READ-TEXT-001_RESULTS.json`

- **結果**: **160 / 160 PASS（`100.0%`）**（8 カテゴリ × 20 ケース）
  1. 日本語・英語・混在UTF-8（絵文字・結合文字・IVS・ZWJ・CRLF/LF・BOM・空白・JSON・テキスト拡張子）: **20/20**
  2. UTF-8 文字境界・連続分割取得（窓幅 `5..24 B` 全件で原本SHA完全一致）: **20/20**
  3. 範囲外・空範囲・異常引数（`0..12000`・不正UTF-8・NUL・文字内1B切り出し等）: **20/20**
  4. `pointerized` 成立・フォールバック（メディア有 / 無）: **20/20**
  5. `RAW`・`base64`・`bytes`・`auto` 完全一致（不正UTF-8/NULの `auto → base64` 含む）: **20/20**
  6. 大容量・`mla_read_many`（`utf8`/`auto`/`base64`/`bytes`）: **20/20**
  7. 既存クライアント互換性（明示 `RAW`・`output_format` 未指定 → `bytes[]`）: **20/20**
  8. scope・検証・Generation・Gemini対象原本（`9,512 B` 非破壊コピー）: **20/20**

### Gemini 報告対象原本（`世界破綻/米国/20261230_アメリカの終焉.md` / `9,512 B`）性能比較

| 方式 | HTTP応答サイズ | 処理時間 | 対旧 `bytes[]` 比 |
|---|---:|---:|---:|
| 旧 `bytes[]` | `75,252 B` | `2.169 ms` | `100.0%` |
| `base64` | `26,572 B` | `1.904 ms` | `35.3%` |
| **`utf8`** | **`20,382 B`** | **`1.433 ms`** | **`27.1%`（72.9%削減）** |
| `pointerized` フォールバック (`utf8`) | `20,658 B` | `1.610 ms` | `27.5%` |

※ トークナイザ実測トークン数は未計測（HTTP/JSON バイト比を実測値として記録し、対 `bytes[]` で概算 3～4 分の 1 に削減と推定）。

---

## 4. 回帰試験・Clippy・ビルド結果

| 項目 | 結果 |
|---|---|
| Rust `--lib --bins` | **31 passed; 0 failed** |
| Rust `--tests`（58スイート） | **全件 PASS**（`mla_contract_001_tests` の `mla_read` スキーマ検証を新契約へ更新し **2 passed; 0 failed**） |
| 既存検索完全性 160 ケース（Release） | **160 / 160 PASS**（新バイナリ再実行結果） |
| `cargo clippy --lib --bins` | **PASS（0 errors）** |
| `cargo build --release` | **PASS（14.85s）** |
| Python `semantic-search/tests` | **1,011 tests OK** |
| Python `ethics-bootstrap/tests` | 22 PASS / 2 FAIL（旧ポート `18130` をハードコード参照するライブ接続試験 `test_T01` / `test_FC_03_04_and_05` によるもの。本Rust変更とは無関係） |

---

## 5. 更新ドキュメント（`mla_inspect` 正規引数 `sha` 統一含む）

- `MemLib2AI/docs/MLA_USER_MANUAL_JA.md`
- `MemLib2AI/docs/MLA_USER_MANUAL_EN.md`
- `MemLib2AI/docs/MLA_AI_USAGE_GUIDE.md`
- `MemLib2AI/docs/MLA_MCP_API_REFERENCE.md`（新16ツール `tools/list` 直生成）
- `MemLib2AI/docs/MLA_QUICK_START.md`
- `MemLib2AI/docs/MLA_GEMINI_SETUP_GUIDE.md`
- `MemLib2AI/docs/MLA_CHATGPT_CUSTOM_MCP_GUIDE.md`
- `MemLib2AI/docs/MLA_GEMINI_CUSTOM_MCP_GUIDE.md`

---

## 6. 本番切替時の注意

- 本工程では **本番サービス（`mla-mcp.service` / `cloudflared-mla.service`）の停止・再起動は未実施**。
- 本番切替を行う場合は **`mla-mcp.service` のみ** を再起動すること（**`cloudflared-mla.service` を再起動すると Quick Tunnel URL が変わるため禁止**）。
