# MLA 実行時設定 (`mla-config.json`)

## 配置場所と読み込み優先順位
1. CLI引数 `--config <PATH>` で指定されたJSONファイル
2. 環境変数 `MLA_CONFIG` で指定されたJSONファイル
3. カレントディレクトリの `mla-config.json`（存在する場合）
4. 上記がいずれも存在しない場合はデフォルト値を使用

※ `--root <DIR>` が明示された場合は設定ファイルの `root` より優先されます。stdio MCP 起動時（`mla mcp`）でも設定ファイルの `root` が読み込まれます。

## 設定書式 (JSON)
```json
{
  "config_version": 1,
  "root": "MemoryLibrary",
  "http_bind": "127.0.0.1:18130",
  "bearer_token_env": "MLA_HTTP_TOKEN",
  "max_request_bytes": 4194304,
  "timeout_secs": 604800,
  "max_concurrent_conns": 64
}
```

## フィールド説明
- `config_version`: 設定スキーマバージョン（現行: `1`）
- `root`: 辞書・原本ストアの格納ルートディレクトリ
- `http_bind`: HTTP MCPサーバーのバインドアドレス
- `bearer_token_env`: Bearer認証トークンを取得する環境変数名
- `max_request_bytes`: リクエストボディの最大バイト数
- `timeout_secs`: リクエスト処理タイムアウト（秒、デフォルト `604800` = 7日間）
- `max_concurrent_conns`: HTTP最大同時接続数
