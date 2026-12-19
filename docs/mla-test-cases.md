# MLA テストケース一覧

## TC-01: 原本登録
- **入力**: テキストファイル
- **期待値**: `register` コマンドが成功し、source map が生成される
- **検証**: `inspect` で整合性が確認できる

## TC-02: 原本検索
- **入力**: 検索クエリ
- **期待値**: `search` で該当原本が見つかる
- **検証**: 見つかった原本のSHA-256が正確

## TC-03: 記憶読み出し（解像度別）
- **入力**: source_sha256、解像度指定（R0/R1/R2/R3/RAW）
- **期待値**: `read` で指定解像度のコンテンツが返る
- **検証**: byte/bit範囲の正確性

## TC-04: 記憶読み出し（範囲指定）
- **入力**: source_sha256、byte-start/end または bit-start/end
- **期待値**: 指定範囲のコンテンツが返る
- **検証**: 範囲が正確に切り出されている

## TC-05: 忘却
- **入力**: source_sha256
- **期待値**: `forget` でtombstone化され、復元不可
- **検証**: 以降の `read` が空になる

## TC-06: 整合性検証
- **入力**: source_sha256
- **期待値**: `inspect` で整合性チェックが成功
- **検証**: source_map_verified が true

## TC-07: 圧縮
- **入力**: 原本
- **期待値**: `compress` でartifactが生成される
- **検証**: artifactから復元できる

## TC-08: HTTP MCPサーバー
- **入力**: HTTPリクエスト（initialize、tools/list、tools/call）
- **期待値**: 正常なJSON-RPC応答
- **検証**: ツール定義と応答の一致

## TC-09: OAuthフロー
- **入力**: oauth/register → authorize → token
- **期待値**: アクセストークンの発行
- **検証**: トークンでの認証が成功

## TC-10: エラーハンドリング
- **入力**: 不正なパラメータ
- **期待値**: 適切なエラー応答（FORBIDDEN/NOT_FOUND/INVALID_INPUT）
- **検証**: エラーメッセージの内容が正確
