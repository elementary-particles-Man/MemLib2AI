# MLA-MCP セッション実行履歴（要求と実行結果の記録）

- **作成日**: 2026-12-20
- **リポジトリ**: `/mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI`
- **ブランチ / 最新コミット**: `main` / `3a1b234`（`origin/main` 同期済み）
- **秘密情報ポリシー**: トークン・認証キー等の秘密値は記載していません。

---

## 実行履歴一覧（時系列）

### 1. ローカル LLM（Qwen4）の監督体制確立
- **要求**: ローカル LLM の Qwen4 にタスクを振り、自身は監督（管理・検証）に回ること。
- **実行・結果**:
  - `qwen4_call_mcp.py --cli` への疎通確認を実施し、`準備完了` の応答を確認。

### 2. テスト仕様書レビューとテスト修正・Linux ビルド通過
- **要求**: 独断で作られたテストを仕様書ベースでレビューし、修正して Linux ビルド・テストを通すこと。
- **実行・結果**:
  - `docs/mla-test-cases.md`、`docs/mla-test-procedure.md`、`tests/mla_core_tests.rs`、`tests/mla_http_tests.rs` のギャップ分析を Qwen4 へ委譲。
  - Qwen4 の事実誤認（`26+2+1` の誤解釈、`fix01` リネーム案）と末尾切れを監督側で補正し、`tests/mla_core_tests.rs`（6 件）と `tests/mla_http_tests.rs`（1 件・警告 2 件解消）を更新。
  - `cargo test --release` で警告 0 件・全テスト通過を確認。

### 3. MLA-MCP 実装監査・契約整合・セキュリティ強化
- **要求**: 監督として検証・修正指示・品質維持を行い、外部 MCP（MLA-MCP）を整備すること。
- **実行・結果**:
  - `docs/MLA-MCP基本設計書.md` / `docs/mla-mcp-contract.json` の `mla_children` / `mla_read` 重複誤記を修正（全 11 ツールに統一）。
  - `src/mla/discovery.rs`: `mla_list_sources` / `mla_find_sources` / `mla_inspect` に `auth.allows_scope` チェックを追加（スコープ外は `FORBIDDEN`）。
  - `src/mla/http.rs`: `/openapi.json` を `tool_definitions()` から全 11 ツール動的生成、`initialize` のプロトコル交渉（`2026-07-28` / `2025-11-25`）、`/dev/urandom` 乱数生成、Bearer 定数時間比較（`constant_time_eq`）、接続カウンタ `ActiveConnGuard`（`Drop`）を実装。
  - `docs/mla-test-procedure.md` の期待件数・警告数を実態に合わせて更新。

### 4. OAuth 厳格化・タイムアウト短縮・公開トンネル起動・招待状整備
- **要求**: 残項目（`redirect_uri` 検証・タイムアウト短縮）の修正、サービス確認、GPT 向け招待状の作成。さらに招待状の指摘を受け、未確定プレースホルダを排除し実測疎通済みの招待状に仕上げること。
- **実行・結果**:
  - `src/mla/http.rs`: `/oauth/register` で非空 `redirect_uris` を必須化し、`/oauth/authorize` と `/oauth/token` で `client_id` / `redirect_uri` の一致検証を追加。
  - `src/mla/config.rs`: デフォルト `timeout_secs` を `604_800` → `60` 秒に変更。
  - `cloudflared-mla.service` を起動し、公開 URL `https://mysterious-insight-campbell-considers.trycloudflare.com` を確定。
  - 実 TLS トンネル経由で `/health` (`200`)、`/openapi.json` (`11 paths`)、`/.well-known/oauth-authorization-server` (`200`)、未認証 `/mcp` (`401`)、認証済み `initialize` / `tools/list` (`200`, `resultType: "complete"`, 11 ツール) を実測。
  - `docs/gpt-mcp-invitation.md` を実測証跡付きの完成版として作成。

### 5. `/openapi.json` 実スキーマ反映
- **要求**: Chrome で確認した `/openapi.json` が汎用オブジェクト（`additionalProperties: true`）になっていた点を改善。
- **実行・結果**:
  - `src/mla/http.rs`: 各 `/mla/*` パスに `tool_definitions()` の実 `inputSchema`・`summary`・`security: [{"bearerAuth": []}]` を出力。
  - `tests/mla_http_tests.rs` にスキーマ検証を追加し、リビルド・再起動・公開 URL 上での実測反映を確認。

### 6. 日本会話用辞書 seed 登録と読み戻し確認・既存アドオン調査
- **要求**: ChatGPT Plus での利用可否調査、既存 MLA アドオンと `React error #185` の調査、日本会話用辞書 seed の登録と読み戻し確認。
- **実行・結果**:
  - 公式情報より、Custom MCP（Developer Mode）は主に Business / Enterprise / Edu 向け案内であること、`chatgpt.com/gpts/editor` が実画面で「現在、GPTの作成と編集は利用できません」（読み取り専用）であることを確認。
  - ストア内 `mla-addon.js.txt`（`8e7b5f4e8ca8`）のバグを特定（`mla-search` が `{needle}`、`mla-read` が `{source_path, max_chars}` を送信）。同ファイルはバニラ JS であり React 未使用。
  - このスレッドの表示内容のみに基づく部分記録 seed を作成・登録し、全確認を実行：
    - `source_sha256`: `e681369482a2be5f3a310376c935033c8fae4d43405a0e1e80a714955f0306d7`
    - `size_bytes`: `1689` / `source_type`: `md`
    - `source_generation`: `original:e681369482a2be5f3a310376c935033c8fae4d43405a0e1e80a714955f0306d7:13512`
    - `mla_list_sources` (`28` → `29` 件)、`mla_inspect`、`mla_read`（`RAW`, `1689` bytes 完全一致）、`mla_verify`（`verified: true`）すべて合格。

### 7. `mla_register` の `path` / `source_name` 不整合修正と反映
- **要求**: `inputSchema` の必須 `path` を正として `dispatch()` と拡張子処理を統一し、`source_name` 競合時の挙動を定義・テストすること。既存 seed は変更しないこと。
- **実行・結果**:
  - `src/mla/register.rs`: `path` を正とし、`source_name` を非推奨互換エイリアスとしてスキーマ明記。異なる値なら `INVALID_INPUT` で拒否、両方欠落も `INVALID_INPUT`。
  - `tests/mla_core_tests.rs`: `register_path_canonical_and_source_name_compat` を追加（テスト合計 35 件）。
  - `mla-mcp.service` を再起動し、稼働中スキーマと既存 seed の不変を確認。

### 8. `mla_verify` 型不整合修正・`mla-addon.js` 修正版作成・公開 E2E・コミット
- **要求**: こちら側で実行できる残作業をすべて実施すること。
- **実行・結果**:
  - `src/mla/retrieval.rs`: `mla_verify` の `expected_generation` / `source_generation` を `["string", "integer"]` に修正。
  - `scripts/mla-addon/mla-addon.js`: 実スキーマ準拠の修正版を作成し、`node --check` とモック E2E に合格。
  - 公開 HTTPS トンネル経由で `/health`・`/openapi.json`・未認証 `401`・`initialize`・`tools/list`・`mla_inspect`・`mla_search`・`mla_read`・`mla_verify`・OAuth フロー（不正 `redirect_uri` 拒否含む）のフル E2E に合格。
  - `main` へコミット・プッシュ（`042ef62`）。

### 9. ChatGPT 実接続確立と `UNKNOWN` エラー解消
- **要求**: ChatGPT から実際に MLA を呼び出せるようにすること。
- **実行・結果**:
  - 実画面で `chatgpt.com/plugins` 経由の OAuth 接続が成立していることを確認。
  - 初回実呼び出しで `mla_status` / `mla_inspect` / `mla_verify` が成功し、`mla_list_sources` / `mla_find_sources` が `UNKNOWN` 失敗。
  - 原因: MCP 仕様では `structuredContent` は JSON オブジェクト必須だが、3 ツールがトップレベル配列を返していた。
  - `src/mla/discovery.rs` / `src/mla/retrieval.rs`: `{"sources": [...]}` / `{"children": [...]}` にラップして修正（`8712240`）。

### 10. OAuth 状態永続化・再接続復旧・全 5 ツール ChatGPT 実測成功
- **要求**: 再起動後の認証エラー／ハングを解消し、ChatGPT から一覧・検索を通すこと。
- **実行・結果**:
  - 原因: `OAuthState` がインメモリのみで、再起動時に `client_id` / `access_token` が消失していた。
  - `src/mla/http.rs`: `<store_root>/.mla-oauth-state.json` へのアトミック永続化（`chmod 0600`）を実装（`9c74e90`）。
  - ChatGPT 側でアプリ削除→再追加後に `clients=1, tokens=1` の永続化を確認。
  - ChatGPT（`日本24起動`）から `mla_status`・`mla_list_sources`・`mla_find_sources`（`e681369482a2`）・`mla_inspect`・`mla_verify` のすべてが成功。
  - `origin/main` へプッシュ完了。

### 11. Qwen4 オンボーディング研鑽（3 ラウンド）
- **要求**: Qwen4 に実務を任せて鍛え、MLA 参加を促すこと。
- **実行・結果**:
  - 第 1 回提出（差し戻し・2/4 不合格）: `mla_search` に `query`、`mla_verify` に `source_sha256` を使用。実 `tools/list` スキーマを提示して指導。
  - 第 2 回提出（再差し戻し）: 引数名は 4/4 正解も、JSON-RPC 2.0 形式崩れと検索語変更・`limit` 欠落を指摘。
  - 第 3 回提出（合格）: 手直しゼロで実サーバーに対し `mla_find_sources` / `mla_inspect` / `mla_search` / `mla_verify` の 4/4 `HTTP 200 PASS`。

### 12. 完全マニュアル整備
- **要求**: 徹底的に丁寧なドキュメント整備を行うこと。
- **実行・結果**:
  - 全 5 パートを Qwen4 へ並列執筆委譲し、監督側で事実訂正（`mla_find_sources` の完全一致誤記→部分一致）・統合・秘密情報スキャンを実施。
  - `docs/mla-complete-manual.md`（387 行 / 27,588 bytes）を作成し `origin/main` へプッシュ（`5365ea5`）。

### 13. Git 同期・ブランチ回収・クリーン化・タイポ修正
- **要求**: ローカルとリモートの同期、ブランチ回収、クリーン化。および手順書タイポの修正。
- **実行・結果**:
  - 未追跡だった `docs/mla-load-test-procedure.md` / `docs/mla-test-cases.md` をコミット・プッシュ（`7eb64a3`）。
  - マージ済みブランチ `feat/cosm-pia-remote-oauth-001` をローカル・リモートから削除し `git fetch --all --prune`。
  - `docs/mla-load-test-procedure.md` の `cmp` 例示タイポを修正・プッシュ（`97e1e36`）。

### 14. DR 用総まとめ JSON 作成
- **要求**: DR にかけるための全リポジトリ総まとめ JSON をルートに作成すること。
- **実行・結果**:
  - 実測情報（全 77 ファイル・最新 12 コミット・実 `tools/list` 11 ツール・OAuth 永続化・systemd 状態）を収集し、Qwen4 生成の DR 分析セクションを検収・統合。
  - `mla-dr-summary.json`（890 行 / 24,430 bytes）をルートに出力・検証済み。

### 15. OAuth `refresh_token` 対応（永続化込み）と GPT 指示作成
- **要求**: 約 2 時間経過後の再認証要求の原因を確認し、`refresh_token` 対応を実装して GPT へ指示すること。
- **実行・結果**:
  - サーバー側 `tokens=2`（両方 `HTTP 200`, `source_count=33`）および `Register` 権限を確認。再認証要求の原因は `expires_in: 3600` に対し `refresh_token` 未対応だった点。
  - `src/mla/http.rs` に永続化対応 `refresh_token`（既存 JSON 後方互換）を実装、`tests/mla_http_tests.rs` に回帰テストを追加。
  - `cargo build --release && cargo test --release` 警告 0 件・35 passed、`mla-mcp.service` 再起動後も既存 `clients=1, tokens=2` が維持されることを実測。
  - `origin/main` へプッシュ（`3a1b234`）し、GPT 送信用の指示文を作成。

---

## コミット一覧（本セッション）

| コミット | 内容 |
|---|---|
| `042ef62` | MLA-MCP 強化・スキーマ/契約整合・`mla-addon.js` 修正・E2E テスト追加 |
| `8712240` | `mla_list_sources` / `mla_find_sources` / `mla_children` の `structuredContent` オブジェクト化 |
| `9c74e90` | OAuth クライアント・トークンのディスク永続化（`.mla-oauth-state.json`） |
| `5365ea5` | `docs/mla-complete-manual.md` 追加（Qwen4 初稿・監督検収統合） |
| `7eb64a3` | `docs/mla-load-test-procedure.md` / `docs/mla-test-cases.md` 回収 |
| `97e1e36` | `docs/mla-load-test-procedure.md` の `cmp` 例示タイポ修正 |
| `3a1b234` | 永続化対応 OAuth `refresh_token` 実装・テスト追加 |

## 未解決・外部境界として残した事項
- 既存 Chrome 拡張の展開済み実体ディレクトリはマシン上で未特定（修正・モック E2E 済み版は `scripts/mla-addon/mla-addon.js` に配置）。
- `mla-dr-summary.json` と本ドキュメント `docs/session-execution-history-20261220.md` は未コミット状態（必要時にコミット・プッシュ）。
- ChatGPT 側からの新規記録本文の登録・読み戻し実行は GPT 側ターンでの確認対象。
