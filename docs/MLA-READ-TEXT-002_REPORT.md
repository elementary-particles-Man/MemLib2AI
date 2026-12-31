# MLA-READ-TEXT-002 — 本番反映・最終受入 完了報告書

- **作成日**: 2027-01-01
- **ステータス**: `PRODUCTION_DEPLOYED_AND_VERIFIED`
- **改善起案者**: **Gemini**（実運用上の `pointerized` `NOT_FOUND` / RAW数値配列 / UTF-8文字境界分断の発見・要件提案）
- **設計管理**: MLA ADMIN GPT
- **実装・検証・本番切替**: agy

---

## 1. 残件是正（`ethics-bootstrap` 旧ポート `18130`）

- `ethics-bootstrap/tests/test_ethics_bootstrap.py`（L26）
- `ethics-bootstrap/tests/test_ethics_fc003.py`（L145）
  - デフォルト URL を `"http://127.0.0.1:18130"` → `"http://127.0.0.1:18000"` へ是正（`MLA_LIVE_URL` 環境変数優先を維持）。
- **結果**: `python3 -m unittest discover -s ethics-bootstrap/tests -p "test_*.py"` → **24 / 24 PASS（`0.852s`）**

---

## 2. 本番切替実績（Quick Tunnel URL 完全維持）

- **バックアップ先**: `/home/flux/mla-backup-20270101-pre-rt02/mla.old`
  - 旧稼働バイナリ（PID `460779`）SHA-256: `af5c7b7521f24a4429530b7330c98202d0d8ab9936590129f8408b56d264a6b2`
- **新稼働バイナリ（PID `969845`）**: `MemLib2AI/target/release/mla`
  - SHA-256（`/proc/969845/exe` 照合済み）: `736718c27b10201eb5d453a03449756ceae4c4964ab508a454407b917b48a7f3`
- **`cloudflared-mla.service`**: **再起動なし**（PID `460797` → `460797`、`CF_UNTOUCHED=true`）
- **維持URL**: `https://sections-territory-helps-video.trycloudflare.com/mcp`
- **Health**:
  - ローカル `http://127.0.0.1:18000/health` → `{"status":"ok"}`
  - 外部 `https://sections-territory-helps-video.trycloudflare.com/health` → `{"status":"ok"}`

---

## 3. 本番実 MCP 受入結果（公開 HTTPS 経由）

対象原本: `世界破綻/米国/20261230_アメリカの終焉.md`（SHA-256 `c9dc90a28fea0e0d330ff978f24b9176daf744ab5aa671bf6c41261bde1d8751`、`9,512 B`）

| 検証項目 | 結果 |
|---|---|
| `initialize` | PASS（`MLA` / `mla-mcp-api-v1`） |
| `tools/list` | **16 tools** |
| `mla_status` | **`source_count: 414`**（全既存記憶維持） |
| `mla_inspect(sha=...)` | `size_bytes: 9512` / `source_generation: original:c9dc90a2...:76096` |
| `mla_read(RAW, output_format="utf8", 0..9512)` | PASS（`bytes` 重複なし、再符号化 SHA-256 完全一致、`receipt.byte_len: 9512`、`receipt.payload_sha256` 一致） |
| `mla_read(view="pointerized")` フォールバック | PASS（`requested_view: "pointerized"`, `effective_view: "raw"`, `fallback_reason: "no_pointerized_artifact_no_embedded_media"`, UTF-8 再符号化 SHA-256 一致） |
| `mla_read(0..12000)` 範囲外 | PASS（`INVALID_INPUT` 明示拒否） |
| 既存 `RAW`（`output_format` 未指定）`bytes[]` 互換 | PASS（`output_format: "bytes"`, 長さ `16`） |
| `mla_verify` | **`verified: true`** |

---

## 4. 将来の改善候補（今回対象外）

- MCP 応答内の `content[0].text` と `structuredContent` における本文重複転送の削減。
- Gemini / GPT 各 Web UI での実利用確認（別確認）。
