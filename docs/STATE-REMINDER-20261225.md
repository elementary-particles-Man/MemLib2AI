# 状態メモ（2026-12-25）— 何をすべきか

## 完了済み（本番稼働）

- MLA-REFINE-LARGE-INGEST-001: 大容量原本の単一登録
  - 本番 18130 / `/home/flux/GPTMem` で新バイナリ再起動済み
  - 11.9MB PDF を単一原本として登録、全量読戻し SHA 一致
  - 100MiB / 1GiB RSS 測定済み
  - Glimmer レビュー是正済み

## 進行中（BRG-ECO 外の実験）

- Xwin アダプタ（`xwin-adapter/`）: Windows 描画系を Vulkan に統一し、
  X-window へ渡す骨格。テーマはオープンなレジストリ（ユーザ自由）。
  これは BRG-ECO の本丸の作業ではない。

## 次にすべきこと（BRG-ECO 本丸）

1. **TUFF-DB-LIGHTWEIGHT の仕様レビューと最終確定**
   - TagDB キー形式 / MeaningDB 値定義 / 即答条件の明文化
2. **tuffbrg と lightweight DB の接続方針**
   - 既存 IngestPipeline との統合 or 別系統の即答ルート
3. **Ctrl+C 停止の確実化検証**
   - `exec RUST_LOG=debug ./target/debug/tuffbrg` でフォアグラウンド起動し SIGINT 確認
4. **History 更新の自動化**（必要なら）
   - `history_compile` の定期実行 or ingest 後の更新
5. **Xwin アダプタ**: Windows 実機での GDI/DirectX/OpenGL フックと
   X.Org 側パッチは未着手。BRG-ECO の本丸とは分離して扱う。

## 注意

- `/history` は `history_out/*.json` の静的経路（仕様上、ランタイム更新しない）。
- 本番原本の削除・上書きは禁止。
- 秘密鍵・PAT・内部 IP は記録しない。
