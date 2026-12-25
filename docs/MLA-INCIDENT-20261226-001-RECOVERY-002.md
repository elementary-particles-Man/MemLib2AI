# MLA-INCIDENT-20261226-001 — RECOVERY-002

## 時系列（実測）

- 2026-12-25 07:39: systemd `mla-mcp.service` が SIGTERM で停止（journal 確認）
- 2026-12-26 03:33: 新バイナリをポート 18130 に起動しようとしたが
  `Address already in use` / `missing MLA_HTTP_TOKEN` で失敗
- 2026-12-26 04:34: 手動で起動し health ok（16 Tool、source_count 291）
- 2026-12-26 04:49: 手動プロセスを停止し、`systemctl --user start mla-mcp.service`
  で正規経路に復旧。health ok、16 Tool、source_count 291

## 影響

- 取得可能な記録: journal に 12-25 07:39 の停止のみ。12-26 の停止は
  本セッションの操作によるもので、ログに残っていない。
- 取得不能: 停止中の API 呼出し失敗数、影響した会話・作業時間。
  推測しない。データ損失は未確認（PDF 全量読戻し SHA 一致、倫理原典 verify true）。

## 原因

- systemd は user スコープの Unit であることを確認しなかった
  （`systemctl status` は system スコープで Unit 不存在と誤報）。
- 停止前に起動条件（EnvironmentFile / Token / Unit）を事前検査しなかった。

## 是正

- `scripts/mla_preflight.sh`: 停止前に Unit・EnvFile・Config・Binary を
  決定論的に検査し、失敗時は停止しない設計。
- 隔離環境で起動→停止を検証（rollback-root、18999）。
- 本番は `systemctl --user start mla-mcp.service` で復旧。

## systemd との不一致

- 過去の本番は user systemd 管理だった。Unit は存在するが
  `systemctl status`（system スコープ）では見えないため誤認した。
