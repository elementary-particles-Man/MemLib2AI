# E. 移行・回復・忘却・受入試験計画（MLA-REFINE-005 / P0）

- **状態**: Draft（P0 策定、ADMIN 承認後に実施）
- **絶対原則**: 既存 55 試験の回帰禁止、既存原本・SHA-256・`BitOrder` / `valid_bit_len` の保全、本番データを破壊試験に使用しない。

## 1. 移行計画（ゼロダウンタイム・後方互換）

1. **Phase M0（バックアップ・基準値記録）**: 本番 `catalog/sources.jsonl`・`aliases.jsonl`・`tombstones/` のチェックサムと件数を読み取り専用で記録。**空き容量不足時は移行を開始しない**。
2. **Phase M1（サイドカー追加）**: 既存 `sources.jsonl` を無変更のまま、`catalog/memories.jsonl` を小規模バッチ・再開可能・dry-run 付きで追記生成。既存 `reg-<sha>.<ext>` は `LegacyTempUnknown` としてマークし、**推測で論理名を補完しない**。
3. **Phase M2（REFINE-004 独立接続案件）**: MCP → `MediaJobQueue` / `manifest.json` 接続は REFINE-005 とは独立案件として既定 `enqueue_conversion=false` で段階検証。
4. **Phase M3（チャンクプール比較試作→採用後有効化）**: ステージング＋全体復元 SHA 照合後の原子的切替。中断時は旧表現を維持し、認可領域内 (`scope_id`) の改版テキスト系のみを対象に試験導入。SSD・バックアップ等で物理消去を保証できない境界を運用報告へ明記する。

## 2. 回復・障害試験計画

| ID | 試験内容 | 合格基準 |
|---|---|---|
| REC-01 | `sources.idx` / `memories.jsonl` 欠損・破損 | JSONL 正本から自動再構築でき、原本欠落ゼロ |
| REC-02 | 変換 Worker の強制終了（SIGKILL 相当） | `recover_stale_running()` が `Pending` へ戻し、入力原本が無傷 |
| REC-03 | 失効 Worker の遅延書き込み | `lease_epoch` 不一致で `StaleLease` 拒否、新成果・`manifest.json` 不変 |
| REC-04 | 複数プロセス（HTTP / CLI / stdio）同時操作 | POSIX `flock` 順序違反・デッドロック・行インターリーブゼロ |

## 3. 忘却・GC 受入試験計画

| ID | 試験内容 | 合格基準 |
|---|---|---|
| FGT-01 | 同一原本の 2 論理名のうち 1 つだけ論理忘却 | 忘却側のみアクセス不可（`FORBIDDEN`/Tombstone）、他方は取得可能 |
| FGT-02 | 全論理名が忘却された後の物理 GC（猶予前） | 猶予期間中は物理オブジェクトが削除されない |
| FGT-03 | 猶予経過後の物理 GC（参照ゼロ確認済み） | 対象物理オブジェクトのみ回収され、別原本の共有チャンクは完全維持 |
| FGT-04 | 実行中 Worker が参照する物理オブジェクトへの GC | GC 対象から除外され、変換失敗・データ消失ゼロ |
| FGT-05 | 忘却済み原本の再登録試行 | Tombstone により拒否（既存 `SourceForgotten` 維持） |

## 4. 既定の受入完了条件（P1以降）

- 既存 55 試験 + 新規 P1 試験が全件 PASS（警告増加なし）
- 隔離環境での **媒体別フル格納オーバーヘッド**（`sources/` + `representations/` + `manifest.json` + `media-jobs.jsonl` + `normalized/` + `catalog/`）の実測記録
- **Rust 製 CDC ベンチマーク**によるスループット・RSS・容量削減率の実測比較
- 本番辞書・OAuth 状態の非破壊確認（`mla_status`, `mla_inspect`, `mla_read (RAW)`, `mla_verify`）

## 5. Rev.0 `MOPT-01〜14` 対応表

| Rev.0 ID | 試験概要 | 対応する本計画 / 実装先 |
|---|---|---|
| MOPT-01 | 同一原本の別名登録 | `aliases.jsonl`（既存検証済）＋ FGT-01 |
| MOPT-02 | 累積ログ・途中編集の RAW SHA 一致 | P1 比較試作（D 拡張） |
| MOPT-03 | チャンク境界跨ぎの範囲取得 | P1 比較試作（必要チャンク部分展開） |
| MOPT-04 | チャンク欠損・破損検知 | P1 比較試作（圧縮表現＋非圧縮 SHA 二重検証） |
| MOPT-05 | 移行途中停止・容量不足 | Phase M0〜M3（dry-run・再開・容量ゲート） |
| MOPT-06 | 並行登録・読取・忘却・回収 | REC-04 ＋ FGT-03/04 |
| MOPT-07 | 共有原本の一方を忘却 | FGT-01 / FGT-03 |
| MOPT-08 | 認可領域の分離 | 認可領域内チャンク共有＋既存 `allows_scope` |
| MOPT-09 | 関係候補・矛盾・改訂 | REFINE-006（P2）対象 |
| MOPT-10 | 検索重複抑制 | REFINE-007（P3）対象 |
| MOPT-11 | 非可逆媒体の契約維持 | REFINE-003/004 既存契約維持 |
| MOPT-12 | MCP E2E・旧クライアント互換 | 既存 55 試験＋P1/P3 回帰 |
| MOPT-13 | 索引再構築時の忘却非復活 | REC-01 ＋ FGT-05 |
| MOPT-14 | 総容量・性能比較 | D ＋ P1 Rust 実測 |
