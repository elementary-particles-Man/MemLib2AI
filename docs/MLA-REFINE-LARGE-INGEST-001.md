# MLA-REFINE-LARGE-INGEST-001 — 大容量原本単一登録是正（実装依頼書）

- 優先度: P0 / 対象: MemLib2AI / MLA
- 状態: **API能力確認と実装依頼書作成まで。コード変更・本番反映は未実施。**
- 日付: 2026-12-25
- 前提: 11.9MB PDF の Base64 8分割退避は緊急措置として維持する。正式な単一原本登録ではない。

## 1. 論理契約（登録契約）

> **論理的には単一原本、物理的な転送・分割・格納は MLA 側で処理する。**

- 利用者 / AI が Base64 分割・復元索引作成を意識・実施しない。
- PDF 固有ではなく、画像・動画・音声・アーカイブ等を含む原本登録基盤とする。
- Base64 は必要な通信経路でのみ使用し、原本の格納形式としない。
- LLM によるバイナリ再生成を必要としない経路（ファイル取得経路）を用いる。
- 「MLA サーバが大容量に対応すること」と「ChatGPT から添付ファイルの原本バイト列を MLA へ渡せること」は別問題。両方を実経路で検証する。

## 2. 発生事象と現行実装の調査結果（実測・静的確認）

### 2.1 HTTP 413 の一次疑い（確定ではない）

| 箇所 | 内容 |
|---|---|
| `src/mla/config.rs:23` | `MlaConfig::default().max_request_bytes = 4 * 1024 * 1024` |
| `src/mla/http.rs:38-39` | `Content-Length > max_request_bytes` で `InvalidInput("payload too large")` |
| `src/mla/http.rs:300-305` | 上記を `413 Payload Too Large` に変換 |
| `src/mla/http.rs:41-43` | Body を `vec![0; content_len]` で全量確保し `read_exact` |

11.9MB（約 12.5M の Base64 文字）はこの 4MiB 上限を単独で超過する。したがって **現行 MLA HTTP サーバ内上限が 413 の十分条件**であり、Cloudflare / MCP Host / JSON パーサの個別実測は未実施である。単純な上限引き上げでは RAM 全展開・JSON 全展開の問題が残る。

### 2.2 現行 `mla_register` のバイナリ受付能力

- `src/mla/register.rs:159-165`: `content_utf8` または `content_base64` を一括 `Vec<u8>` 化。
- `src/mla/register.rs:237-263`: Base64 を手動デコード（全量）。
- `src/mla/register.rs:167`: 全バイト SHA-256 を一括計算。
- `src/mla/register.rs:181-187`: `auto` は `md|txt|json|html` かつ >=1KiB のみ chunk_pool、それ以外は legacy。
- `src/mla/register.rs:199-217`: `register_bytes_in_chunk_pool_with_id` / `register_bytes_legacy_with_scope` へ全量渡し。
- `src/source.rs:780,926,956`: `register_bytes_in_chunk_pool_with_id` / `register_file_in_chunk_pool_with_id` / `register_bytes_legacy_with_scope` が既存の格納・世代・排他制御を持つ。

### 2.3 再利用可能な既存資産

- Chunk Pool: `src/chunk_pool.rs`（既存テスト・世代管理あり）。
- MediaJobQueue: `src/media.rs:658` `MediaJobQueue`（`Pending/Running/Completed/Failed`、claim/complete/fail、排他制御あり。登録トランザクションの参考実装）。
- 登録トランザクション・論理パス・SHA-256・世代・scope/忘却: `src/source.rs`。
- `.mla-tmp/` 孤児回収: `src/mla/register.rs:40-107`（PID 死確認 + 年齢）。
- 11ツール構成（API v1）: `src/mla/mod.rs:138-145` の `dispatch_tool`。分割転送専用 API は公開されていない（`mla_capabilities` 実呼出し成功の報告と整合）。
- MCP stdio は read-only 2ツール（`docs/mla-ai-contract.json`）で、登録は HTTP `/mla/*` / `/mcp` 経由。

### 2.4 未確定（実測していない）

- Cloudflare のリクエスト上限、MCP Host の上限、JSON パーサ上限、ChatGPT 添付ファイルの原本バイト列取得経路。
- 100MB / 1GiB の実格納容量・ピーク RSS・転送量。

## 3. 実装要求（候補 API — 名称は既存設計との整合を優先）

- `register_begin`: 原本登録開始（`total_bytes`, `expected_sha256`, `logical_path`, `scope_id`, `memory_id` を受理し `upload_id` を発行）。
- `register_chunk`: 分割データ転送（`upload_id`, `chunk_index`/`byte_offset`, `sha256`（片）, payload）。
- `register_status`: 受領済み範囲確認（再開位置の決定）。
- `register_commit`: 原本全体の検証・登録確定（全量 SHA-256 検証後、単一 `memory_id` / 単一原本として登録）。
- `register_abort`: 未確定登録の中止。

### 必須契約

1. 原本バイト列を一切改変しない。
2. 転送片 SHA-256 と原本全体 SHA-256 を検証する。
3. 転送片を独立した記憶として登録しない。
4. 登録確定後は単一 `memory_id`、単一原本として扱う。
5. 転送中断後の再開を可能とする。
6. 重複転送によるデータ破損を防止する（冪等な chunk 記録 / offset + hash 照合）。
7. 全量を RAM へ展開しない（ストリーミング書き込み・固定サイズバッファ）。
8. 不完全な登録を検索・閲覧・索引化の対象にしない。
9. 既存の scope、忘却、世代、排他制御契約を維持する。
10. Base64 は通信経路でのみ使用し、格納形式としない。
11. ファイル取得経路を確認し、LLM によるバイナリ再生成を必要としない。

## 4. 既存 PDF の復旧手順（対象）

- 索引: `世界破綻/PJソース/現行ソース原本退避索引_20261225.md`
- SHA-256: `ad2173e37201797bb365ed3e20e785d2f50cf40043697387c3b5ddc3b218593c`
- 手順: 全 8 分割片を MLA から実際に読み戻し → 索引に従い復元 → SHA-256 完全一致確認 → 新規機構で単一 PDF として登録 → RAW 読戻しで SHA-256 一致確認 → 既存分割退避データは削除しない。

## 5. 受入試験（最低限）

- 今回の 11.9MB PDF 実原本 / 100MB 級 / 1GiB 級バイナリ
- 転送途中切断・再開 / 分割片破損・欠落・重複・順序逆転 / 登録確定前のプロセス強制終了
- 同時登録 / scope 不一致 / 忘却処理との競合
- 原本全量読戻し・SHA-256 一致 / ピーク RSS・転送量・実格納容量測定
- ローカル試験だけでなく、実際の ChatGPT 接続経路で登録可能かを確認する

## 6. 開発境界

- 意味論インデックス開発とは独立。Relay/CLEAR の現行開発を中断・変更しない。
- PDF 解析機能の新規開発は含まない。
- 本番原本の削除・上書きを禁止する。
- Glimmer による独立レビューを実施する。

## 7. 完了報告に必要なもの

HTTP 413 の発生原因、変更箇所、実装契約、実測値、試験結果、残存制約を報告し、MLA へ登録・検証すること。

## 8. 本書で未実施の事項

コード変更、100MB/1GiB 実測、ChatGPT 実経路検証、既存 8 分割片の読戻し復元はすべて未実施。現状の証拠は静的調査と `mla_capabilities` の成功報告のみ。
