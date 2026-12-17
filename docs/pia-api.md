# PIA API リファレンス

`cosm-pia-mcp-api-v1` は、PIA（Privacy Intelligence Agent）のMCP Tool群を定義する。

## 共通エラーコード

- `FORBIDDEN`：権限不足
- `NOT_FOUND`：リソースが見つからない
- `INVALID_INPUT`：不正な入力
- `INTERNAL_ERROR`：内部エラー

---

## Tools

### pia_capabilities

PIAがサポートしている機能の一覧を取得する。

**引数**: なし

**戻り値**: サポートされている機能のリスト

**エラー**: 共通エラーコードを参照

---

### pia_status

PIAの現在の状態を取得する。

**引数**: なし

**戻り値**: PIAの状態情報（稼働状況、接続先など）

**エラー**: 共通エラーコードを参照

---

### pia_list_sources

利用可能なデータソースの一覧を取得する。

**引数**: なし

**戻り値**: データソースのリスト

**エラー**: `FORBIDDEN`, `INTERNAL_ERROR`

---

### pia_find_sources

特定の条件に一致するデータソースを検索する。

**引数**:
- `query` (string): 検索クエリ

**戻り値**: マッチしたデータソースのリスト

**エラー**: `INVALID_INPUT`, `FORBIDDEN`, `INTERNAL_ERROR`

---

### pia_inspect

特定のデータソースの詳細情報を取得する。

**引数**:
- `source_id` (string): データソースID

**戻り値**: データソースの詳細情報

**エラー**: `NOT_FOUND`, `INVALID_INPUT`, `FORBIDDEN`, `INTERNAL_ERROR`

---

### pia_search

PIAのデータソース内を検索する。

**引数**:
- `query` (string): 検索クエリ
- `limit` (number, optional): 最大取得件数（デフォルト: 10）

**戻り値**: 検索結果のリスト

**エラー**: `INVALID_INPUT`, `FORBIDDEN`, `INTERNAL_ERROR`

---

### pia_children

指定されたノードの子要素を取得する。

**引数**:
- `node_id` (string): ノードID

**戻り値**: 子要素のリスト

**エラー**: `NOT_FOUND`, `INVALID_INPUT`, `FORBIDDEN`, `INTERNAL_ERROR`

---

### pia_read

特定のPIAノードの内容を読み取る。

**引数**:
- `node_id` (string): ノードID

**戻り値**: ノードの内容

**エラー**: `NOT_FOUND`, `INVALID_INPUT`, `FORBIDDEN`, `INTERNAL_ERROR`

---

### pia_read_many

複数のPIAノードを一括で読み取る。

**引数**:
- `node_ids` (array of strings): ノードIDの配列

**戻り値**: 各ノードの内容のリスト

**エラー**: `NOT_FOUND`, `INVALID_INPUT`, `FORBIDDEN`, `INTERNAL_ERROR`

---

### pia_verify

PIAノードの整合性検証を行う。

**引数**:
- `node_id` (string): ノードID

**戻り値**: 検証結果（成功/失敗）

**エラー**: `NOT_FOUND`, `INVALID_INPUT`, `FORBIDDEN`, `INTERNAL_ERROR`

---

### pia_register

新しいPIAノードを登録する。

**引数**:
- `node_data` (object): ノードデータ

**戻り値**: 新規作成されたノードID

**エラー**: `INVALID_INPUT`, `FORBIDDEN`, `INTERNAL_ERROR`

---

### pig_children

PIG（Privacy Intelligence Gateway）の子要素を取得する。

**引数**:
- `node_id` (string): ノードID

**戻り値**: 子要素のリスト

**エラー**: `NOT_FOUND`, `INVALID_INPUT`, `FORBIDDEN`, `INTERNAL_ERROR`

---

### pig_read

PIGノードの内容を読み取る。

**引数**:
- `node_id` (string): ノードID

**戻り値**: ノードの内容

**エラー**: `NOT_FOUND`, `INVALID_INPUT`, `FORBIDDEN`, `INTERNAL_ERROR`
