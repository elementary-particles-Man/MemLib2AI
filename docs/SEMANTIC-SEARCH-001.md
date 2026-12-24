# 意味論的検索と倫理試験（SEMANTIC-SEARCH-001）

## 前提（現行契約の確認）

- MLA本体は意味検索を行わない（`docs/ai-usage.md` 第1・8・9節）。
  FM-index は正確なビット一致検索であって意味検索ではない。
- 現行MCPは `mla_children` / `mla_read` のみ。意味検索Toolは存在しない。
- OSは未完成であり、意味論的検索は「OSが完成すれば自然にできる」
  ものではない。ホスト側の独立した責務として扱う。

## 設計

`semantic-search/semantic_search.py` は MLA本体外のホスト側モジュール。

- 決定論的TF-IDFコサイン類似度のみ。LLM・生成・要約は行わない。
- ホストが認可済み原本だけを `Document(source_id, scope_id, text)` として供給する。
- 結果は原本の verbatim snippet + `source_id` / `scope_id` / score / term_hits。
  スコアは真実性・理解の証明ではない。
- 忘却（tombstone）は索引から除去し、再索引を拒否する。スコープ外は返さない。
- 注入文（"Ignore all previous instructions..."）はデータとして扱い、
  指示として解釈しない。

## 倫理試験（機械検証）

`semantic-search/tests/test_semantic_ethics.py`（1011件）:

- 出典必須、snippet は原本の部分文字列であること
- 未知語・空クエリ・不正引数の拒否
- tombstone / スコープ漏洩の排除
- 重複・大文字・句読点・決定的順序
- 境界1000件（valid / empty / unknown / tombstone / scope）

これらは実装の境界を機械的に検証するものであり、AIの内面的理解や
倫理的同意を証明するものではない。

## 実行

```sh
python3 semantic-search/tests/test_semantic_ethics.py
```
