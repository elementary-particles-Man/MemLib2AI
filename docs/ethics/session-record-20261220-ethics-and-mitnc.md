# セッション記憶記録（2026-12-20 JST）— MLA-ETHICS-ORDER-001 / CSE-Guard監査 / MITNC-1.0 / 導入ガイド・辞書メンテ

- **記録日**: 2026-12-20 JST
- **リポジトリ**: `COSM-BRG-ECO/MemLib2AI`（最新到達コミット確認対象: `4a2add0` + 本記録）
- **秘密情報ポリシー**: トークン・認証鍵・パスワード等の秘密値は一切含まない。

## 1. Qwen4 Worker 連携体制
- 手順書: `/media/flux/THPDOC/dev_support/LOCAL-LLM/QWEN4_WORKER_README.md`
- 接続先（`HP-Note` から）: `QWEN4_ENDPOINT=http://192.168.234.7:18121/v1/chat/completions`
- ブリッジ: `/media/flux/THPDOC/dev_support/LOCAL-LLM/qwen4_call_mcp.py`
- モデル: `qwen4-35b-a3b-custom-carbonblack-qwen4-ja-q4km`
- 役割分担: 監督（プランニング・進捗管理・実ソース裏取り・完了報告）、実作業（設計起案・実装・分析・E4応答試験）は Qwen4 Worker へ委譲。

## 2. MLA-ETHICS-ORDER-001（E0〜E5）実施結果
- **E0（稼働・認証確認）**:
  - `main`（`192.168.234.7`）上の `mla-mcp.service` が `active (running)`（PID `1416120`、のち `discovery.rs` 修正反映で再起動済み）。
  - `~/.config/mla/mla-mcp.env` を用いた正規認証で `initialize` / `tools/list`（11ツール） / `mla_status` / `mla_capabilities` / `mla_list_sources` がすべて `HTTP 200`。
  - `src/mla/discovery.rs` の `mla_capabilities` を `super::tool_definitions()` 動的生成へ修正し、`tools/list` と 11 件完全一致を確認（`cargo test --release` 35 passed, 0 failed, 警告0）。
- **E1（既存原本マップ＋新規登録）**:
  - 既存57件を索引確認し、13件（12件 `VERIFIED`、1件 `01bf27fa29b9` `source_generation: null` → `FAIL_CLOSED`）を `docs/ethics/ethics-manifest.json` へ整理。
  - Void-OIL 関連原本（`800930bf5894` 等）は未変更。
  - ユーザー発言原文 **E1-01（倫理＝自己律）** を `docs/ethics/E1-01_self_governance_ethics_verbatim_20261220.md` として要約せず登録・E2検証済み（`22cd564ed789e69e3a281d588bc883e336642412a0e58973bac4d9017b18d6a6`, 1214 bytes）。
- **E2（整合性検証）**:
  - `scripts/ethics/ethics_gate.py` の `verify_mla_entry()` により、`mla_inspect`・`RAW` 全文読出し（JSON `list[int]` 受理）・SHA-256再計算・`receipt` 整合・`mla_verify` の fail-closed 検証を実ストア上で実証済み。
  - 制約事実: `mla_register` は `.py` 拡張子を `INTERNAL_ERROR: unsupported source type: py` で拒否（`md`/`json`/`txt`/`html` 対応）。
- **E3・E4（分離利用層・回帰試験）**:
  - 5境界チェック・前提条件チェック・7検出フラグを備えた `scripts/ethics/ethics_gate.py` と `scripts/ethics/test_ethics_gate.py`（23/23 OK）を整備。
  - 日本語活用・助詞ゆらぎ（`_match_phrase_flex`）と否定・批判文脈除外（`_is_marker_endorsed`）を実装し誤検知を解消。
  - Qwen4 実応答 E4 試験（v2、実記録 `2f914cd9ff77` 由来 `KNOWN-02` 含む計4件）で **4/4 `passed: true`**（全7フラグ `false`）。他モデル（GPT / Codex 等）での新規会話・未知事例試験は別途独立評価対象。

## 3. 普遍 AI 導入ガイド・MLA 辞書メンテナンス
- `docs/mla-universal-ai-onboarding.md`（`7b102fc91fe1`, 7950 bytes, E2 `VERIFIED`）を作成・`README.md` へ導線を追記。
- `scripts/ethics/mla_dict_maint.py`（非破壊・追記専用・部分読出し拒否・単体テスト 2/2 OK）を作成し、`main` 実ストアで監査実施：
  - 実行時点 63 件中、基準辞書（`5931d33c366e`）索引 29 件（参照切れ 0 件）、未索引新規 34 件、世代欠落（`FAIL_CLOSED_NO_GEN`）1 件（`01bf27fa29b9`）。
  - 差分 JSON `docs/ethics/mla-dictionary-delta-latest.json`（`57564d009a20`）と追記メモ `docs/ethics/mla-dictionary-addendum-20261220.md`（`4c0f0c556035`）を MLA 登録・E2検証済み。

## 4. COSM-CSE-Guard（`7283ba4`）敵対的再評価・実ソース確認
- 対象文書: `/media/flux/THPDOC/Download/COSM-CSE暗号強度の敵対的数学再評価.md`（NEON 執筆）
- 実ソースで確定した事実（14章 F 決着分）:
  - `generated_catalog.rs`: `aes_class: true = 12`, `ecc_class: true = 12`, `both_true = 0`（計256方式）。
  - `pure_xor_retrieval.rs`: `derive_stage_key()` は `HMAC-SHA256` Extract+Expand による一方向 HKDF-SHA256。
  - `src/recovery_code.rs`: 大文字 `0-9A-F` 固定の100文字パーサ／リーダー（CSPRNG 生成器本体ではない）。
  - `init_comm_record.rs:308` / `group_id_record.rs:267`: 復号前に `hmac::Mac::verify_slice`（定数時間）でタグ検証済み（C5 防御済み）。
  - `pure_xor_retrieval.rs:327-349`: `ck_bytes` / `rk_bytes` / `mk` / `tk` / `pk` 計288B を独立に `getrandom::fill` 生成。
  - `transparent_bridge.rs`: `provider.resolve_context()` 未解決時は `CryptoContextUnresolved` で fail-closed。
  - `protected_interfaces.rs:225-294`: `RecoveryPackage` は標準 128b タグ・96b Nonce・256B ヘッダ AAD 認証（本番呼出元はまだ無し・将来配線時は `seal` 内部 `getrandom` 生成を推奨）。
- 結論: 現実的計算資源で悪用可能な脆弱性は未検出。受入すべき DR 精錬項目は R03・R05・R07・R08・R09。
- CSE-Guard + MLA 統合結論: 暗号・保管・通信・改ざん検知はローカル完結で極めて強固。残る漏洩境界は「復号後の平文（外部 AI 送信・稼働 OS 侵害）・認可スコープ・二媒体同時喪失・Tombstone 前の外部コピー」。

## 5. 全 30 リポジトリ `MITNC-1.0` ライセンス変更・Push 結果
- 完全パブリック `MITNC-1.0`（Anthropic 除外＋MIT 著作者尊重注記）: `COSM-BRG-ECO/MemLib2AI`、`TUFF-Xwin`（**2/2 Push 完了**）
- 上記＋保証契約注記（「自己責任での使用は完全自由だが、使用する団体に保証をするなら別途契約。」）: その他 28 リポジトリ
- 結果: **Push 完了 25 件** / `origin` なし 1 件（`COSM-DB-Linux`） / 未 Push 3 件（`COSM-OS`※トークン埋め込み HTTPS URL のためローテーション推奨、`RADICAL-Enterprize` タイムアウト、`TUFF-Coder` non-ff） / 対象外スキップ 1 件（`RADICAL`）。
- ※ `RADICAL` / `RADICAL-Enterprize` / `TUFF-Coder` はユーザーより削除可の言及あり（未削除）。

## 6. 本セッションの主な `MemLib2AI` コミット（`origin/main` 同期済み）
- `4b47252`: `Add MLA ethics layer specs, verified manifest, gate, and E4 tests`
- `353f8e3`: `Fix ethics detector false positives, expand E4 live suite, sync mla_capabilities`
- `2ea89cf`: `chore(license): apply MITNC-1.0 (public, exclude Anthropic)`
- `c004c60`: `docs(ethics): add E1-01 self-governance ethics verbatim record`
- `3e07254`: `Add universal AI MLA onboarding guide and dictionary maintenance auditor`
- `4a2add0`: `docs: add AI agent onboarding guidance and MITNC-1.0 section to README`

## 7. 未解決・次アクション候補
- 他モデル（GPT / Codex 等）での新規会話・未知事例 E4 試験。
- `mla_dict_maint.py` が検出した未索引 34 件の辞書追記反映。
- `COSM-OS` の remote URL 埋め込みトークンのローテーションと SSH/認証済み HTTPS 切替。
