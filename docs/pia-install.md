

---

## Windows 導入手順 (`pia.exe`)

### 1. リリースバイナリのビルド
MSVC (`vcvars64.bat`) 環境で `pia.exe` をビルドします。
```cmd
cargo build --release --bin pia
```
生成された `target\release\pia.exe` を任意の配置先（例: `C:\Program Files\PIA\pia.exe`）へコピーしてください。
※ コード署名は別プロジェクトで対応済みのため、本リポジトリでは署名なしバイナリを生成します。

### 2. 設定ファイルと起動
1. `pia.exe config-init --config pia-config.json --root GPTMem` で設定ファイルを生成します。
2. stdio MCP として利用する場合:
   ```cmd
   pia.exe mcp-server --config pia-config.json
   ```
3. HTTP MCP（常駐）として利用する場合は、[pia-deployment.md](pia-deployment.md) の Windows Task Scheduler 手順を参照してください。


### 3. Authenticode 単一署名手順（配布用）
既存のコード署名証明書を用いて `signtool` で単一署名を行います（未署名版は `pia-unsigned.exe` として保持）。
```cmd
copy target\release\pia.exe target\release\pia-unsigned.exe
signtool sign /fd SHA256 /a /tr http://timestamp.digicert.com /td SHA256 target\release\pia.exe
```
