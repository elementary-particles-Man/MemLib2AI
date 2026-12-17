# Architecture

`sources/<sha256>/original.*`が正本です。`catalog/sources.jsonl`は入力形式、UTF-8/BOM、改行、サイズ、相対パス、取り込み時刻を記録します。`normalized/`は再生成可能な構造化ビューで、H1=会話、H2=セッション、H3=ターンです。各ターンはrole/timestamp/message_idを推測せず、原文SHA-256とbyte rangeを持ちます。`packs/`はZIP搬送物です。

Phase 1ではChatGPT Exporterの行頭`## Prompt:`/`## Response:`だけを認識し、Markdown fenced code block内の同名文字列は境界にしません。`source-map.json`はversion 2.0.0で、原文byte range・body range・node_id・parser warningを保持します。Prompt/Response件数が不均衡でも欠落補完は行いません。

Rust P0-A/P0-B は `SourceIdentity`（完全 SHA-256、byte 長、有効 bit 長、bit 順序）とcatalog由来の原本世代を保持します。旧catalogでは `original:<sha256>:<valid_bit_len>` を決定論的fallbackとし、登録世代が存在する場合は同一SHAでもその世代をsidecar結合に使用します。圧縮表現は独立した representation generation であり、辞書 generation、code-table generation、Frame index generation と混同しません。原本 Anchor は全て半開区間 `[start, end)` です。

解像度は保存データを捨てる階層ではありません。R0 は source root、R1 は source-map の構造と原本参照、R2 は message raw range、R3 は message body range、RAW は明示された byte/bit range です。構造がない一般文書は `UNPARSED` として扱い、要約や意味的 Top-K は生成しません。

## RC1供給境界
AIは認可済みsourceと取得目的を持ち、PH/HARNESSが権限・予算・応答対応を管理し、PIGが決定論的原本取得を担当する。MCPはpig_children/pig_readのみ。原本登録、圧縮・FM-index検索、所有者忘却は別途認可されたホスト操作。詳細は[AI利用契約](ai-usage.md)と[正式ABI](fm-index-persistence-v1-proposal.md)。
