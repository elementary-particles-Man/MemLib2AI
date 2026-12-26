# MLA-LANG-TMPFS-001 — COSM-Lang 専用 tmpfs 領域（Rev.1）

## 1. 目的

MLA 管理下に COSM-Lang 専用の揮発性 Linux 標準 tmpfs 領域を設け、既存 MLA 確定記憶領域（SourceStore / Chunk Pool）と完全分離する。

本仕様は、COSM-Lang および COSM-Relay が揮発性領域を介して通信データを一時的に保持・転送するための、決定論的かつ安全な領域管理契約を定義する。

## 2. 先行指令の撤回

以下の先行指令は撤回済みであり、本 Rev.1 が正本とする。

- データ復旧
- swap 条件検証
- 再起動時の揮発性保証
- 上記に付随する試験要求

本 Rev.1 においては、データ消失時の復元・再送は通信主体（COSM-Lang / COSM-Relay）の責務とする。

## 3. MLA の責務

MLA は以下の責務を負う。

- 領域確保
- 容量管理（デフォルト 64 MiB = 67,108,864 バイト、設定可能）
- アクセス管理（owner 一致・パストラバーサル拒否）
- 領域解放

## 4. 基本仕様

### 4.1 領域の性質

- Linux 標準 tmpfs を使用する。
- `/proc/mounts` 最長一致判定 `is_path_on_tmpfs` により tmpfs 上にあることを判定する。
- `require_tmpfs` で強制可能とする。
- 既存 MLA 確定記憶領域（SourceStore / Chunk Pool）と完全分離する。

### 4.2 実装方針

- 完全 Rust（`std` のみ、`unsafe` なし）
- 完全決定論（`BTreeMap`）
- 生バイト列扱い（意味解釈なし）
- 並行アクセス直列化（`Mutex<LangTmpfsState>`、`Send + Sync`）
- オーバーフロー保護（`checked_add` / `saturating_sub`）

### 4.3 データ消失時の処理

外部削除・縮小や I/O 失敗時は `LangTmpfsError::Lost` を返却する。

復元・再送は通信主体（COSM-Lang / COSM-Relay）の責務とする。

## 5. 実装対象外

以下の事項は実装対象外とする。

- データ復旧
- バックアップ
- 永続化
- swap 制御
- 独自再送機構
- 意味解釈
- 自動圧縮
- 自動記憶登録
- 通信履歴管理

## 6. 接続契約（COSM-Lang / COSM-Relay 向け）

### 6.1 モジュール

```rust
memlib2ai_core::lang_tmpfs
```

### 6.2 トレイト

```rust
pub trait LangTmpfsContract: Send + Sync { /* ... */ }
```

### 6.3 主要型

- `LangTmpfsConfig`
- `LangTmpfsStatus`
- `LangTmpfsError`
  - `NotFound`
  - `CapacityExceeded`
  - `AccessDenied`
  - `Lost`
  - `AlreadyExists`
  - `InvalidInput`
  - `NotTmpfs`
  - `IoError(String)`

### 6.4 定数

```rust
pub const DEFAULT_CAPACITY_BYTES: usize = 64 * 1024 * 1024;
pub const DEFAULT_MOUNT_PATH: &str = "/run/mla-lang-tmpfs";
```

### 6.5 操作

全メソッドは `&self` とする。

- `allocate`
- `write`
- `read`
- `free`
- `list_ids`
- `used`
- `capacity`
- `available`
- `is_tmpfs`
- `root`
- `status`（`(used, capacity)` タプル）
- `detailed_status`

### 6.6 Relay の通信機能

Relay の通信機能は MLA 確定記憶エンジン（`source` / `resolution` / `compression` / `chunk_pool`）に一切依存しない。

## 7. 受入試験結果サマリ

`tests/lang_tmpfs_001_tests.rs` の 13 項目を全て合格とする。

1. 領域確保
2. バイナリ/オフセット書込読出
3. 容量管理
4. 8スレッド並行アクセス
5. アクセス管理/パストラバーサル拒否
6. 容量超過/オーバーフロー
7. NotFound/Lost
8. 領域解放
9. 確定記憶非干渉
10. 実機 Linux tmpfs 検証
11. `LangTmpfsContract` トレイトオブジェクト
12. `list_ids` 決定論的順序
13. 設定/状態ヘルパー
