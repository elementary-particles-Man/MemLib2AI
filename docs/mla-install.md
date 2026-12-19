

---

## Windows 導入手順 (`mla.exe`)

### 1. リリースバイナリのビルド
MSVC (`vcvars64.bat`) 環境で `mla.exe` をビルドします。
```cmd
cargo build --release --bin mla
```
生成された `target\release\mla.exe` を任意の配置先（例: `C:\Program Files\MLA\mla.exe`）へコピーしてください。
※ コード署名は別プロジェクトで対応済みのため、本リポジトリでは署名なしバイナリを生成します。

### 2. 設定ファイルと起動
1. `mla.exe config-init --config mla-config.json --root MemoryLibrary` で設定ファイルを生成します。
2. stdio MCP として利用する場合:
   ```cmd
   mla.exe mcp-server --config mla-config.json
   ```
3. HTTP MCP（常駐）として利用する場合は、[mla-deployment.md](mla-deployment.md) の Windows Task Scheduler 手順を参照してください。


### 3. Authenticode 単一署名手順（配布用）
既存のコード署名証明書を用いて `signtool` で単一署名を行います（未署名版は `mla-unsigned.exe` として保持）。
```cmd
copy target\release\mla.exe target\release\mla-unsigned.exe
signtool sign /fd SHA256 /a /tr http://timestamp.digicert.com /td SHA256 target\release\mla.exe
```
