# COSM-PIG — CPU RC1 正式供給版

**主利用者はAIです。** PIGはAIが認可済み原本を決定論的に取得し、自ら考察するための記憶基盤です。RAGや回答生成器ではありません。

- [AI利用契約（最初に読む）](docs/ai-usage.md)
- [機械可読MCP契約](docs/pig-ai-contract.json)
- [ホスト導入・運用・復旧手順](docs/operator-runbook.md)
- [正式FM-index v2 ABI](docs/fm-index-persistence-v1-proposal.md)
- [PH正式供給](docs/ph-handoff-006.md)
- [RC1承認記録](docs/rc1-approval-record.md) / [クロージング](docs/rc1-closure.md) / [後続工程](docs/deferred-backlog.md)

AIは認可済みsource_sha256を受け取り、tools/listからpig_childrenとpig_readを発見して利用します。R0→children→R2/R3/RAWで必要範囲を取得し、世代・Receiptを検証します。登録、忘却、圧縮、検索は現在のMCPに公開されず、ホストの別途認可された経路に属します。実運用CLI検索には明示--rootが必須です。

承認済み実装基準: `e311be9f7ca5063ae9b640f01b846d91c2e593f9`。開発Branch `codex/COSM-PIG-P0-EX-004` の供給成果を利用し、親gitlinkと照合してください。

以下は既存Phase0〜3およびRust開発経緯の記録です。現行運用については上記RC1文書を優先します。

## 歴史記録：PageIndex2GPT Phase 0

会話ログを不変原文、構造化Markdown、任意のPageIndex派生物、搬送Packに分離して保存する実装です。

- 入力は UTF-8（BOM有無を許容）の `md`, `txt`, `json`, `html` のみ。
- 原文はバイト列のまま `sources/<sha256>/original.*` に保存します。
- 同じSHA-256は一度だけ保存し、変更版は別SHA-256になります。
- PageIndexが設定されていない場合は `SKIPPED_BLOCKED` と記録します。
- 出力先は既定で `$HOME/GPTMem`。`GPTMEM_ROOT`で変更できます。

```sh
PageIndex2GPT/scripts/bootstrap.sh
PageIndex2GPT/scripts/import-logs.py ./logs
PageIndex2GPT/scripts/build-index.py --all
PageIndex2GPT/scripts/pack-memory.py --all
python3 PageIndex2GPT/tests/test_phase0.py
```

Phase 2のローカルTreeとliteral検索：

```sh
GPTMEM_ROOT="$HOME/GPTMem" PageIndex2GPT/scripts/build-tree.py --source-sha SHA256
GPTMEM_ROOT="$HOME/GPTMem" PageIndex2GPT/scripts/query.py --source-sha SHA256 --literal '検索語'
GPTMEM_ROOT="$HOME/GPTMem" PageIndex2GPT/scripts/query.py --source-sha SHA256 --ordinal 198
```

`pageindex2gpt-local`は公式PageIndex Treeではありません。公式SDK/API未設定時の決定論的な代替表示であり、実索引成功とは別 status です。

## Phase 3 E2E

`verify-phase3-response.py`は、実AI応答が既存の確定成果を保持し、未確認事項を断定せず、`q`だけの成功で長文障害を合格にしないことを自動採点します。実行結果と応答本文はprivateな`$HOME/GPTMem/audits`に保存し、Gitへ入れません。長文WebSocket受信・処理完了・SIGINTは親BRGの実行環境で別々に検証します。

## Rust P0-A/P0-B reference core

Rust の共通核は `pageindex2gpt-core` です。既存の `GPTMEM_ROOT`、`catalog/sources.jsonl`、`sources/<sha256>/original.*`、`normalized/*/source-map.json` を読み取り、原本を変更せずに SHA-256、byte/bit anchor、構造取得、第一段可変 bit 辞書符号、独立 zstd Frame、部分復元を実行します。Rust 経路は既存 Python 経路を置換せず、同じ原本に対する検証可能な参照実装です。

```sh
cargo test --all-targets
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings

cargo run --release --bin pig -- inspect \
  --root "$GPTMEM_ROOT" --source-sha SHA256
cargo run --release --bin pig -- children \
  --root "$GPTMEM_ROOT" --source-sha SHA256 --limit 50
```

PH への取得契約は `pig read` と `pig children` です。`R0` は原本 root、`R1` は構造・anchor、`R2` は選択 Turn の marker を含む原本範囲、`R3` は選択 Turn の body 範囲、`RAW` は明示 byte/bit 範囲です。R1〜R3 は生成要約を作らず、全て原本 anchor に到達します。`--budget-bytes` を超える場合は意味的切捨てをせず `BUDGET_EXCEEDED` と相対 `next_cursor` を返します。

新規原本は、既存の `GPTMEM_ROOT` に登録してから同じ `children`/`read`/MCP 契約で取得できます。登録はSHA-256を先に確定し、同一SHA-256の再登録を冪等に処理し、原本とRust Source Mapを生成します。

```sh
cargo run --release --bin pig -- register \
  --root "$GPTMEM_ROOT" --input ./new-source.md
```

```sh
cargo run --release --bin pig -- read \
  --root "$GPTMEM_ROOT" --source-sha SHA256 \
  --resolution R3 --ordinal 1 --budget-bytes 4096
cargo run --release --bin pig -- read \
  --root "$GPTMEM_ROOT" --source-sha SHA256 \
  --resolution RAW --bit-start 1 --bit-end 17
cargo run --release --bin pig -- compress \
  --root "$GPTMEM_ROOT" --source-sha SHA256 --artifact .scratch/pig-artifact.json
cargo run --release --bin pig -- benchmark \
  --root "$GPTMEM_ROOT" --source-sha SHA256
cargo run --release --bin pig -- experiment \
  --root "$GPTMEM_ROOT" --source-sha SHA256
```

`benchmark` は同一原本について、原本直接 Zstd、固定 byte-ID + Zstd、第一段単独、統合frame経路の payload/辞書/符号表/index/実保持容量、生成・符号化・圧縮・全復元時間、range の実読取/展開量、peak RSS を出力します。`--frame-token-limit N` でフレーム条件を固定して比較できます。統合経路は旧Stage1 bit frameと、原本byte範囲をframe単位でZstd化する `raw-bytes+zstd` を総保持量で比較して選択します。旧 `pig-stage2-zstd-frames-v1` artifact（`payload_codec`なし）はStage1として復元できます。当時は数値目標や正式永続ABIを固定しませんでした。現行FM-index v2は正式承認済みです。

`experiment` は既存形式を変更せず、Rust の bounded reference path として、daachorse 重複 byte 候補、非 byte 整列 bit 候補、DP と最長一致、Huffman + Zstd、rANS、fst/sbits 索引、Frame 単位完全一致検索、Frame hash 差分、RGB24/bit-plane/u32/u64 配置を比較します。DP は先頭 131072 bit の実験範囲に制限し、出力中の `MEASURED`、`MEASURED_SAMPLE`、`NOT_RUN`、`NOT_CONNECTED` を統合結果と混同しません。PHOTON tokenizer と TANS はこの環境では未接続・未実施です。新規圧縮時は循環しない階層辞書と実行時FM-indexを構築し、任意bit境界・Frame境界横断の完全一致を原本走査と照合します。`pig compress --artifact PATH` は既存JSON artifactとは別に、原本Identityへ結合した検証済み `PATH.fmidx` sidecarを原子的に公開します。実運用では `pig search --root "$GPTMEM_ROOT" --artifact PATH --needle-hex HEX` がsidecarを再読込して、再起動後も原本を展開せずに直接検索します。sidecarがない旧artifactは既存Bloom/Frame検索へ安全にfallbackし、存在するsidecarが破損・世代不一致の場合は拒否します。検索Bloomは新規frameでは256bit/frameのcompact indexを使い、旧artifactやindexなしの場合は全frame走査へfallbackします。
