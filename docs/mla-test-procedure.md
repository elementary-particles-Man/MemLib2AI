# MLA 正常動作確認テスト手順書

## 目的
MLA本体の正常動作を確認するための標準手順。

## 前提
- リポジトリ: `/mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI`
- ビルド: `cargo build --release`
- テスト実行: `cargo test --release`

## 手順

### 1. ビルド確認
```bash
cd /mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI
cargo build --release
```
期待値：ビルド成功、警告0件。

### 2. ユニット・統合テスト
```bash
cargo test --release
```
期待値：全テスト合格（26+7+1件）、0失敗。

### 3. CLI動作確認
```bash
./target/release/mla --help
./target/release/mla register --input /tmp/sample.md --root /tmp/mla-test
./target/release/mla inspect --source-sha <SHA> --root /tmp/mla-test
./target/release/mla read --source-sha <SHA> --resolution R0 --root /tmp/mla-test
./target/release/mla forget --source-sha <SHA> --root /tmp/mla-test
```
期待値：各コマンドが正常に完了し、期待される出力を得る。

### 4. HTTP MCPサーバー動作確認
```bash
# サービス起動
systemctl --user start mla-mcp.service

# ヘルスチェック
curl http://127.0.0.1:18130/health

# MCP initialize
curl -X POST http://127.0.0.1:18130/mcp \
  -H "Authorization: Bearer $MLA_HTTP_TOKEN" \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize"}'
```
期待値：`{"status":"ok"}` と initialize の応答。

### 5. OpenAPI確認
```bash
curl http://127.0.0.1:18130/openapi.json | jq '.paths | keys'
```
期待値：11件のMLAツールパスが存在。

## 合格基準
- 全ステップでエラーなし
- 期待値との一致
