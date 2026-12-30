# MLA-PRODUCTION-DEPLOY-001 — 本番導入・開発収束 完了報告書

- **作成日**: 2026-12-30
- **ステータス**: `PRODUCTION_DEPLOYED_AND_VERIFIED`（開発工程クローズ候補）
- **対象リポジトリ**: `MemLib2AI` / `COSM-BRG-ECO`（`COSM-Relay` / `COSM-TAGG` 本体は未変更）

---

## 1. 本番稼働情報（切替完了）

| 項目 | 値 |
|---|---|
| 固定RC Commit（`MemLib2AI`） | `439a13a533089f1ed6a82c60e55e91baef8cee38` |
| 稼働バイナリ | `MemLib2AI/target/release/mla`（PID `460779`） |
| 稼働バイナリ SHA-256（`/proc/460779/exe` 照合済み） | `af5c7b7521f24a4429530b7330c98202d0d8ab9936590129f8408b56d264a6b2` |
| 設定正本（ADDENDUM-01） | `/mnt/thpdoc/Develop/SUPPORT/LOCAL-LLM/mla.json`（`0.0.0.0:18000`） |
| 本番ストア | `/home/flux/GPTMem`（`397 sources`） |
| `mla-mcp.service` | `active` |
| `cloudflared-mla.service` | `active`（転送先 `http://127.0.0.1:18000`） |
| 新 Quick Tunnel URL | `https://sections-territory-helps-video.trycloudflare.com`（DNS伝播待ちのためローカルからの解決は `ERR: Name or service not known` を記録） |
| 旧ポート `18130` | 停止済み（`old_port_18130_closed: true`） |

---

## 2. バックアップ・切戻し情報

- **バックアップ格納先**: `/home/flux/mla-backup-20261230-pre-deploy`
  - 旧稼働バイナリ: `mla.old`（SHA-256 `e01a82df16d98768e1e5869b09c00ff196f6dee24473fb08e647b991dd053703`）
  - 旧設定: `mla-config.json.old`（`127.0.0.1:18130`）
  - 旧 systemd ユニット: `mla-mcp.service.old`, `cloudflared-mla.service.old`
  - 停止状態で取得したストア整合バックアップ: `GPTMem/`（`493M`）
- **切戻し手順**:
  1. `systemctl --user stop cloudflared-mla.service mla-mcp.service`
  2. `mla.old`・`mla-config.json.old`・`*.service.old` を復元（切替後に新規登録された原本を失う無条件ストア上書きは禁止）
  3. `systemctl --user daemon-reload && systemctl --user start mla-mcp.service cloudflared-mla.service`
  4. `http://127.0.0.1:18130/health` と既存記憶 `mla_verify` を確認

---

## 3. P0 / ADDENDUM-02 受入結果（切替前ゲート）

1. **ADDENDUM-02 検索完全性・大量ケース受入試験**:
   - 報告書: `MemLib2AI/docs/MLA-SEARCH-COMPLETENESS-001_REPORT.md`
   - 機械可読結果: `MemLib2AI/docs/MLA-SEARCH-COMPLETENESS-001_RESULTS.json`
   - 結果: **160 / 160 PASS（完全一致率 `100.0%`）**、False Positive **0**、False Negative **0**、重複 **0**、不正原本参照 **0**、日本語 `fulltext` スポット検証 **PASS**
2. **本番非破壊コピー互換性試験**:
   - `/home/flux/GPTMem` の非破壊コピー（`397 sources`）で隔離 Release `mla mcp-http` を起動し検証。
   - `mla_verify` **25 / 25 PASS**、`mla_read(RAW, 0..32)` **25 / 25 PASS**、`ethics_bootstrap` 非強要 **PASS**。
3. **Glimmer 分割独立レビュー**:
   - `config.rs` / `http.rs` へ分割して再実施したが、再度 `120s` タイムアウトのため中断。
   - 代替独立検証として Rust Clippy（0 errors）、全回帰（58スイート / 214 passed / 0 failed）、Python（24 + 1011 OK）、ADDENDUM-02（160/160）、本番非破壊コピー試験でゲート成立を確認。

---

## 4. P2 本番稼働確認結果（`http://127.0.0.1:18000`）

| 検証項目 | 結果 |
|---|---|
| `/health`（localhost:18000） | `{"status":"ok"}` |
| `/health`（LAN:18000） | PASS（`health_lan_18000_ok: true`、IP非記載） |
| 認証なし `/mcp` 拒否 | PASS（HTTP `401`） |
| `initialize` | PASS（`mla-mcp-api-v1`） |
| `tools/list` | PASS（**16 tools**） |
| `mla_capabilities`（倫理原典非強要） | PASS |
| 既存記憶件数（`mla_list_sources`） | **`397`** |
| 既存記憶 `mla_verify`（5件サンプル） | **5 / 5 PASS** |
| 既存記憶 `mla_read(RAW, 0..32)`（5件サンプル） | **5 / 5 PASS** |
| 旧ポート `18130` 閉鎖確認 | PASS |
| `cloudflared-mla.service` | `active`（新 Quick Tunnel URL 発番済み） |

> 本番ストア汚染防止のため、P2 確認ではダミー文書の本番登録は行っていません（常駐Worker自動索引・通常登録・大容量登録・再起動維持は P1 隔離実HTTP受入および ADDENDUM-02 160ケース試験で確認済み）。

---

## 5. 注意事項・後続工程

- **Cloudflare Quick Tunnel URL 変更**: `cloudflared-mla.service` 再起動により TryCloudflare URL が `https://sections-territory-helps-video.trycloudflare.com` に更新されています（外部クライアントが旧URLを参照している場合は更新または固定Named Tunnel化を推奨）。
- **ローカルクライアントの `18130` 参照**: `/mnt/thpdoc/Develop/SUPPORT/LOCAL-LLM/` 内の運用ドキュメント（`MLA_USAGE_GUIDE.md`、`GLIMMER_SYSTEM_PROMPT.md` 等）に旧 `18130` 記載があります。`18000` 統一後の案内更新を推奨します。
- **別工程スコープ**: `COSM-OS/DB Authority` ABI、倫理評価閾値・禁書庫仕様、Windows/WSL2 対応は後続工程とします。
