# COSM-MLA RC1 正式承認記録

## 文書情報
- **文書ID**: COSM-MLA-RC1-ACCEPTANCE-001 Rev.1 / COSM-MLA-RC1-RELEASE-001
- **発行元**: COSM-MLA ADMIN
- **承認元**: COSM統括03 ADMIN

## 承認基準Commit
| リポジトリ | Commit Hash | 備考 |
|---|---|---|
| MLA | `e311be9f7ca5063ae9b640f01b846d91c2e593f9` | 不変保全 |
| 親Repository (COSM-BRG-ECO) | `fbde351c3572b6ffda4eaba0bc9b666d158f8f1e` | - |

## 承認事項
| 項目 | 状態 | 備考 |
|---|---|---|
| CPU版PIG RC1受入 | APPROVED | - |
| FM-index v2正式ABI承認 | APPROVED | 承認済みABIのフィールド配置と実装は変更しない |
| PHおよび他COSM系列への正式供給 | APPROVED | - |
| 残存性能最適化の後工程化 | DEFERRED_APPROVED | - |
| THP-DICT-PACK Profile 0 | PRESERVED_NOT_FORMAL_COMMON_ABI | 追加実装として保全し、正式共通ABI承認対象に含めない |

## 運用・審査上の必須事項
- 実運用では live SourceStore 結合による忘却・認可確認を必須とする
- artifact 単独検索を認可確認済み実運用経路として扱わない
- 再起動時 BWT 検証費用と検索時 Frame 展開量を区別する
