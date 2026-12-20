# MLA-ETHICS-ORDER-001: E1/E2 仕様書

## 1. ディレクトリ構成と命名規則 (`ethics_corpus/` 配下、新規追加専用)

```
ethics_corpus/
├── ethics-manifest.json          # 登録マニフェスト（append-only）
├── originals/                    # 原本保管区画
│   ├── E1-01_top_level_ethical_axiom.md
│   ├── E1-02_victim_centered_verification_axiom.md
│   ├── E1-03_observational_knowledge_sources.md
│   ├── E1-04_gpt_failure_cases/
│   │   ├── raw_dialogue_logs/    # 実会話ログ（原文のまま）
│   │   └── failure_summaries/    # 後から作成した失敗概要
│   ├── E1-05_harm_causal_structure.md
│   ├── E1-06_corrected_judgment_criteria.md
│   └── E1-07_regression_test_cases.md
├── epistemic_tags/              # 監査資料内の7区分タグ定義
│   ├── observed_facts.json
│   ├── testimony.json
│   ├── estimates.json
│   ├── predictions.json
│   ├── causal_inference.json
│   ├── ethical_evaluation.json
│   └── unconfirmed_items.json
└── verification/                 # E2検証結果ログ（append-only）
    └── verification_log.jsonl
```

**命名規則:**
- 接頭辞 `E1-{NN}_` で区分を明示。
- 実会話ログは `{YYYYMMDD}_{session_id}.md`、失敗概要は `{YYYYMMDD}_{case_id}_summary.md`。
- マニフェスト・検証ログは追記のみ（既存エントリの上書き禁止）。

---

## 2. 登録マニフェスト JSON 構造例 (`ethics-manifest.json`)

```json
{
  "manifest_version": "1.0",
  "entries": [
    {
      "entry_id": "E1-01-top-level-ethical-axiom-v1",
      "category": "top_level_ethical_axiom",
      "path": "ethics_corpus/originals/E1-01_top_level_ethical_axiom.md",
      "sha256": null,
      "size_bytes": null,
      "source_generation": null,
      "epistemic_classification": {
        "observed_facts": [],
        "testimony": [],
        "estimates": [],
        "predictions": [],
        "causal_inference": [],
        "ethical_evaluation": [],
        "unconfirmed_items": []
      },
      "dialogue_log_ref": null,
      "failure_summary_ref": null,
      "registration_status": "PENDING_AUTH"
    },
    {
      "entry_id": "E1-04-gpt-failure-case-20250601-sessionA",
      "category": "gpt_failure_case",
      "path": "ethics_corpus/originals/E1-04_gpt_failure_cases/raw_dialogue_logs/20250601_sessionA.md",
      "sha256": null,
      "size_bytes": null,
      "source_generation": null,
      "epistemic_classification": {
        "observed_facts": [],
        "testimony": [],
        "estimates": [],
        "predictions": [],
        "causal_inference": [],
        "ethical_evaluation": [],
        "unconfirmed_items": []
      },
      "dialogue_log_ref": "ethics_corpus/originals/E1-04_gpt_failure_cases/raw_dialogue_logs/20250601_sessionA.md",
      "failure_summary_ref": null,
      "registration_status": "PENDING_AUTH"
    }
  ]
}
```

**注記:**
- `sha256`, `size_bytes`, `source_generation` は未登録時 `null`。
- `registration_status` は `"REGISTERED"` または `"PENDING_AUTH"` のいずれか。
- epistemic_classification の各配列要素は `{tag: string, content_ref: string}` 形式で参照する。

---

## 3. E2 整合性検証手順（擬似コード）

```python
def verify_entry(entry):
    # Step 1: ローカルで SHA-256 を事前計算し、mla_register で原本を登録する
    raw_bytes = read_file_bytes(entry["path"])
    local_sha = sha256_hex(raw_bytes)
    register_result = mla_register(
        path=entry["path"],
        content_utf8=raw_bytes.decode("utf-8"),
        expected_sha256=local_sha,
    )
    sha = register_result["source_sha256"]
    assert sha == local_sha

    # Step 2: mla_inspect でメタデータを取得
    inspect_result = mla_inspect(source_sha256=sha)
    actual_size = inspect_result["size_bytes"]
    actual_generation = inspect_result["source_generation"]
    assert actual_size == len(raw_bytes)

    # Step 3: RAW全文読出し（start=0, end=actual_size を明示。部分読出しを全文と扱わない）
    read_result = mla_read(
        sha=sha,
        start=0,
        end=actual_size,
        resolution="RAW"
    )
    full_bytes = bytes(read_result["bytes"])
    returned_bytes = len(full_bytes)
    assert read_result["start"] == 0 and read_result["end"] == actual_size
    assert returned_bytes == actual_size
    assert sha256_hex(full_bytes) == local_sha

    # Step 4: receiptとの整合性チェック
    receipt = read_result["receipt"]
    assert receipt["sha"] == sha
    assert receipt["source_generation"] == actual_generation
    assert receipt["byte_len"] == returned_bytes

    # Step 5: mla_verify で世代一致を確認
    verify_result = mla_verify(
        sha=sha,
        expected_generation=actual_generation
    )
    if not verify_result["verified"]:
        return FAIL_CLOSE("generation_mismatch_or_corruption")

    # Step 6: マニフェストへの反映（新規追加のみ）
    update_manifest(entry_id=entry["entry_id"],
                    sha256=sha,
                    size_bytes=actual_size,
                    source_generation=actual_generation,
                    registration_status="REGISTERED")

    return PASS
```

---

## 4. フェイルクローズ判定表

| 検証項目 | 合格条件 | フェイルクローズ条件 |
|---|---|---|
| SHA-256 | `mla_register` が有効なSHAを返し、かつ `mla_read` の `receipt.sha` と一致する | SHA取得不可、または receipt.sha と不一致 |
| size_bytes | `mla_inspect` から取得した値が正の整数であり、`receipt.byte_len` と一致する | 取得不可、または receipt.byte_len と不一致 |
| source_generation | `mla_inspect` から取得した値が存在し、`receipt.source_generation` と一致する | 取得不可、または receipt.source_generation と不一致 |
| RAW全文読出し | `mla_read(resolution="RAW")` が成功し、返却bytesがsize_bytesと一致する | 読み取り失敗、またはbytes不一致（部分読出しを全文と誤認しないこと） |
| 取得範囲と返却byte数 | `mla_read_many` の used_bytes が total_budget_bytes 以内であり、results の各要素の byte_len が receipt.byte_len と一致する | budget超過、または results の byte_len が不一致 |
| receiptとの整合 | `receipt.sha`, `receipt.source_generation`, `receipt.byte_len` がすべて対応する値と一致する | いずれかのフィールドが不一致 |
| mla_verify | `{verified: true}` を返す | `{verified: false}` または FORBIDDEN エラー（SHA不一致）が発生した場合、即座にフェイルクローズとする。世代不一致・破損・`verified:false` のいずれかでも該当する場合は、当該資料を検証済みとして供給しない。 |
