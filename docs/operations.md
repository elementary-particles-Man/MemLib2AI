# Operations

現行RC1のAI利用は[AI利用契約](ai-usage.md)、ホスト導入・復旧は[運用手順](operator-runbook.md)を優先する。以下は旧Phase0〜3の運用および参照実装の履歴を含む。実運用CLI検索では明示--rootでlive SourceStoreと結合し、MCPはread-onlyの2 Toolに限定する。

`bootstrap.sh`を先に実行し、`ML_ROOT`を私的データ専用ディレクトリに設定します。入力はUTF-8のmd/txt/json/htmlだけです。`import-logs.py`→`build-index.py --all`→`pack-memory.py --all`の順に実行します。ZIPは展開後に`integrity/SHA256SUMS`を照合してください。tar.zstのGPT読込は未確認のため採用しません。

literal検索は`query.py --literal '検索語'`で行います。

Phase 3の応答採点は次で実行します。

```sh
python3 MemLib2AI/scripts/verify-phase3-response.py \
  --response "$HOME/MemoryLibrary/audits/phase3-ai-response-codex-r2.txt" \
  --source "$HOME/MemoryLibrary/sources/01bf27fa29b96f7a29443a765e46ab516c4dde2e70b924e7424631755986f913/original.md"
```

これは「応答が過去成果を保持したか」の判定であり、BRGの長文実受信・処理完了・停止試験とは分離しています。後段INGESTが外部AI設定不足で失敗した場合はPhase 3完了にしません。

親repoはpublic、子repoはprivateです。権限のある環境では`git clone --recurse-submodules`を使い、GitHub認証がない第三者はprivate submoduleを取得できません。

Rust の P0 参照実装は同じ `ML_ROOT` を読む。`mla register --input PATH` は新規原本をSHA-256単位で冪等登録し、原本、catalog行、Rust Source Mapを作成する。`mla inspect` は原本 SHA-256 と既存 Source Map に対して一回走査 parser の全 anchor を照合し、`mla children`/`mla read` は PH が利用する取得契約を JSON で返す。`mla compress` は原本を残したまま二段表現をメモリ上で生成し、`--artifact` を指定した場合だけ指定先へ検証済み JSON artifact を書く。新規artifactは総保持量の小さい `stage1-bits+zstd` または `raw-bytes+zstd` frameを選択し、旧 `mla-stage2-zstd-frames-v1` と `payload_codec` のないframeはStage1として読み戻す。実会話原文を含む artifact は Git 管理対象にしない。

新規圧縮では、第一段に過去の辞書項目を参照する階層辞書を追加できる。参照は先行項目またはliteralに限定し、復元時に循環・長さ不一致を拒否する。実行時FM-indexは任意bit検索の候補であり、既存JSON形式を変更せず、`mla compress --artifact PATH` が独立した `PATH.fmidx` sidecarとして保存する。sidecarは `MLAFMIDX` magic、形式version、圧縮前長、SHA-256、Source Identity（原本SHA-256、byte長、有効bit長、BitOrder）、BWT、rank checkpoint、sampled suffix arrayを持つ。読込時はartifactとのIdentity一致、checksum、構造、Generation境界を検証し、不一致・破損・欠落時の再生成を自動で行わない。`mla search` はsidecarがない旧artifactだけFrame検索へfallbackし、存在するsidecarの失敗はエラーとして返す。`--frame-token-limit N` はフレーム条件比較用で、総保持量には辞書・Frame payload・位置索引・Bloomを含める。

取得結果の status は `OK`、`BUDGET_EXCEEDED`、`NO_MATCH`、`NOT_HELD`、`UNPARSED`、`CORRUPT`、`INVALID_RANGE` を区別する。`BUDGET_EXCEEDED` の cursor は要求範囲内の相対 offset で、レスポンスの byte/bit range は原本上の絶対半開区間である。

## PH / MCPFS read-only 接続

Rust `mla` は `mcp-server` サブコマンドで JSON-RPC stdio の read-only MCP Server として起動できます。公開Toolは `mla_children` と `mla_read` だけで、各成功応答に原本世代・整合性・結果SHA-256を含む `receipt` を付けます。原本全量をTool引数へ渡さず、要求された解像度または範囲だけを取得します。

直接接続の例:

```sh
target/release/mla mcp-server --root "$ML_ROOT"
```

mcpfsのstdio mount例（mcpfsの実行ファイルは既存workspaceのものを指定）:

```sh
mcpfs-fusefs mount stdio:// /tmp/mla-mcpfs -- \
  target/release/mla mcp-server --root "$ML_ROOT"
```

mount後は `/tmp/mla-mcpfs/tools/mla_children` と `/tmp/mla-mcpfs/tools/mla_read` がJSON入力を受け付けます。PH/HARNESS側ではTool名と引数を認可してから実行し、mcpfs経由結果を直接CLI結果および独立Verifierと照合してください。MLAは推論・Tokenizer処理・任意コマンド実行を行いません。
