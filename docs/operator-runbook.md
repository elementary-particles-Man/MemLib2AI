# COSM-PIG RC1 — ホスト導入・運用・保守
文書ID: COSM-PIG-OPERATOR-RUNBOOK-001
主利用者AI向け正本は[AI利用契約](ai-usage.md)。本書はホスト/所有者/保守担当向け。既存実装の操作だけを示す。

## 1. 導入と固定
認可済みGitHubアクセス、Rust/Cargo（使用toolchainは実機で記録）、zstd依存のビルド環境を用意。承認済み実装は `e311be9f7ca5063ae9b640f01b846d91c2e593f9`。最新供給文書のcommitと親gitlinkは[承認記録](rc1-approval-record.md)および親ans.jsonを照合する。mainはRC1供給Branchではない。親から利用する場合、認可済み親開発Branch `chore/add-pageindex2gpt-submodule` を取得し、git submodule update --init --recursiveで固定された子を取得する。既存作業treeに未管理変更がある場合は破棄せず、隔離checkoutを使用する。
子Repository単独で、開発Branchまたは承認済みcommitを認可されたcheckoutに取得した後:
```sh
cargo build --locked --release --bin pig
cargo test --locked --all-targets
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
sha256sum target/release/pig
```
報告済み基準binary SHA-256: 32a6c96e3be1c01e0d1adf78733ce9476c30cfbad8af5f07db56f46111f46222、25 Rust tests PASS。異なるtoolchain/ビルド環境で同一binary hashになる保証ではない。原本SHA照合と機能回帰は別。公式PageIndexとPhase0〜3は既存親環境の試験契約を参照。Rust MCP利用の前提として外部PageIndexやGPUは要求しない。

## 2. 隔離した最小利用例
bash互換shell、sha256sum、jqを使う検証例。jqは検証用でPIG実行時依存ではない。実原本や既存GPTMemではなく新規一時rootだけを使う。
```sh
set -eu
umask 077
PIG="$PWD/target/release/pig"
WORK=$(mktemp -d)
ROOT="$WORK/store"
mkdir -p "$ROOT"
printf '# Fixture\n\n## Prompt:\n\nhello world\n\n## Response:\n\nanswer\n' > "$WORK/fixture.md"
"$PIG" register --root "$ROOT" --input "$WORK/fixture.md" > "$WORK/register.json"
SHA=$(jq -er '.source_sha256' "$WORK/register.json")
GEN=$(jq -er '.source_generation' "$WORK/register.json")
test "$SHA" = "$(sha256sum "$WORK/fixture.md" | cut -d ' ' -f1)"
"$PIG" inspect --root "$ROOT" --source-sha "$SHA"
"$PIG" children --root "$ROOT" --source-sha "$SHA" --limit 20 > "$WORK/children.json"
NODE=$(jq -er '.children[0].node_id' "$WORK/children.json")
"$PIG" read --root "$ROOT" --source-sha "$SHA" --resolution R3 --node-id "$NODE" --budget-bytes 3
"$PIG" read --root "$ROOT" --source-sha "$SHA" --resolution R3 --node-id "$NODE" --budget-bytes 3 --cursor 3
"$PIG" read --root "$ROOT" --source-sha "$SHA" --resolution RAW --bit-start 1 --bit-end 17
"$PIG" compress --root "$ROOT" --source-sha "$SHA" --artifact "$WORK/artifact.json" > "$WORK/compress.json"
jq -e --arg sha "$SHA" '.status == "PASS" and .full_restore.byte_exact and .full_restore.sha256 == $sha' "$WORK/compress.json"
"$PIG" search --root "$ROOT" --artifact "$WORK/artifact.json" --needle-hex 68656c6c6f
wc -c "$WORK/artifact.json" "$WORK/artifact.json.fmidx"
```
検証対象: 登録SHA・世代、inspect PASS、childrenの実在node、R3の部分取得とcursor継続、RAW 16 valid bits、圧縮全復元SHA一致、search結果と実原本の一致、実保存ファイル容量。この例の実行結果は今回のADMIN作業では未測定。過去の実機回帰PASSと混同しない。
登録はUTF-8 md/txt/json/htmlを対象とし、同一SHAの冪等登録。RAWは元のbyte/bit範囲取得、compressは全復元照合結果を返す。独立したrestore CLIは現行コマンドにない。圧縮表現の復元ライブラリはCompressionStore::restore_all等を使用する。原本を圧縮artifactに置き換えない。

## 3. AIへ接続する
ホストは上記で得たSHAとGEN、認可済みrootをAIに渡す。MCP設定はホスト製品に合わせ、実行fileを絶対パス、引数を配列で指定する。例（汎用stdio設定の概念例であり特定製品の設定schemaではない）:
```json
{"command":"/absolute/path/target/release/pig","args":["mcp-server","--root","/authorized/GPTMem"]}
```
tools/listはpig_childrenとpig_readのみ。AIにshell・所有者操作の権限を付与する必要はない。ホストは認可範囲と結果検証を担当する。mcpfsは既存binaryで[PH handoff](ph-handoff-006.md)のmount手順を使用する。実装例は[AI利用契約](ai-usage.md)。mcpfsの有無でPIG MCP単体の供給可否を変えない。

## 4. 保存・忘却・障害復旧
| 保存物 | 位置/性質 |
|---|---|
| 原本 | sources/<sha256>/original.*、正本 |
| Catalog | catalog/sources.jsonl、登録と世代 |
| Source Map | normalized/配下のsource-map.json、派生 |
| 忘却 | forgotten/<sha256>.json、tombstone |
| 圧縮表現 | 明示--artifactのJSON、隣接.fmidx、派生 |
| 回帰・搬送 | 旧Phase0〜3成果は既存operations.md参照 |

原本・catalog・tombstone・設定・許可された派生物を一貫した時点で保全し、復元は別rootに行ってSHAと世代を照合する。最新tombstoneを尊重し、古いバックアップから忘却済み原本を再公開しない。所有者許可と外部キャッシュ・バックアップへの忘却適用が必要。自動復元/外部消去ツールは未提供。
sidecarがない旧artifactは既存Frame検索へfallback可能。存在する破損/不一致sidecarは拒否。両fileは別々に原子的公開されるので組合せを検査する。原本の認可・SHA・世代・tombstoneを確認してから、新規artifactパスに再生成し検証する。壊れた正本は使用停止し、許可済みバックアップから別rootへ復旧する。原本やtombstoneを削除して不整合を隠さない。
忘却試験は上記の隔離fixtureのみで、所有者が明示承認した場合に実施:
```sh
"$PIG" forget --root "$ROOT" --source-sha "$SHA" --artifact "$WORK/artifact.json"
# children / read / compress / live-root search / re-register が拒否されることを確認
```
明示指定された派生file以外の外部コピーまで消去する保証はない。forgetの削除対象は正確なpathに限定し、全rootの一括削除はしない。

## 5. 運用状態と保守
MCP通信エラーと取得statusを分離。期待世代とreceipt不一致、CORRUPTは利用停止し記録。NOT_HELDを自動再登録で解決しない。権限管理・source候補供給はホスト責務。原本・辞書・実artifact・認証情報はGitに格納しない。
実保存容量はJSONとsidecarを実測し、原本・catalog等を含む総保有量は別途計測。C0 RC1報告は原本318248 B、論理合計310588 B、JSON+sidecar実file合計1960734 Bであり、現時点の実file圧縮達成と読み替えない。起動時BWT検証と検索時Frame展開を区別。後続8項目は[後続工程台帳](deferred-backlog.md)で管理し、RC1供給を止めない。
実装やABIを変える場合は別WORK・承認・回帰・報告・開発BranchへPush・親gitlink同期・Remote照合を行う。mainや承認基準を無断変更しない。障害時はans.jsonに対象commit、再現条件、観測、判定、未実施、次の是正を記録する。
