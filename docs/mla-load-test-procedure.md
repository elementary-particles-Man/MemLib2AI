# MLA 負荷試験手順書

## 目的
HDD負荷と長期稼働に対するMLAの耐性を検証する。

## 前提
- 使い捨てテストルート: `/tmp/mla-stress`
- 元のコマンド: `/mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI/target/release/mla`

## 手順

### 1. 大量登録テスト
```bash
MLA=/mnt/thpdoc/Develop/COSM-BRG-ECO/MemLib2AI/target/release/mla
ROOT=/tmp/mla-stress
rm -rf $ROOT && mkdir -p $ROOT

# 大小さまざまな20件のファイルを生成
for i in $(seq 1 20); do
  sz=$((1024*i))
  dd if=/dev/urandom of=$ROOT/src$i.bin bs=$sz count=1 2>/dev/null
done

# すべて登録
for i in $(seq 1 20); do
  $MLA register --input $ROOT/src$i.bin --root $ROOT
done
```
期待値：全20件が正常登録される。

### 2. 検索・読み戻しテスト
```bash
# 各原本のSHAを取得し、inspectとreadで復元確認
for f in $ROOT/*.bin; do
  sha=$(sha256sum "$f" | cut -d' ' -f1)
  $MLA inspect --source-sha $sha --root $ROOT > /dev/null
  $MLA read --source-sha $sha --resolution RAW --root $ROOT > /tmp/read-$sha.bin
  cmp $ROOT/src$i.bin /tmp/read-$sha.bin
done
```
期待値：すべてのファイルが完全一致。

### 3. 強制終了からの復旧テスト
```bash
# サービスを突然終了させ、再起動後に整合性を確認
systemctl --user kill mla-mcp.service -s SIGKILL
sleep 2
systemctl --user restart mla-mcp.service
curl http://127.0.0.1:18130/health
```
期待値：サービスが正常に復帰し、health が応答。

### 4. 長時間稼働確認（オプション）
```bash
# 10分間の継続稼働でメモリリークや性能劣化を確認
for i in $(seq 1 100); do
  $MLA register --input $ROOT/src$i.bin --root $ROOT
done
```
期待値：全登録が完了し、応答時間が劣化していない。

## 合格基準
- 全テストでエラーなし
- 復元されたデータが完全に一致
- サービスが異常終了後も正常に復帰
