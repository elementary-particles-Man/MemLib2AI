# MLA Quick Start（最短導入手順）

本手順だけで **MemoryLibrary2AI (MLA)** のビルド、設定、起動、動作確認まで完了します。

## 1. ビルド

```bash
git clone https://github.com/elementary-particles-Man/MemLib2AI.git
cd MemLib2AI
cargo build --release
```

生成バイナリ: `target/release/mla`

## 2. 設定ファイル `mla.json` の作成

標準設定（LAN共有可能、`0.0.0.0:18000`）:

```json
{
  "config_version": 1,
  "root": "./MemoryLibrary",
  "network": {
    "bind_address": "0.0.0.0",
    "port": 18000
  },
  "bearer_token_env": "MLA_HTTP_TOKEN",
  "max_request_bytes": 4194304,
  "timeout_secs": 604800,
  "max_concurrent_conns": 64
}
```

localhost のみに制限する場合は `"bind_address": "127.0.0.1"` を指定します。

## 3. 起動

```bash
export MLA_HTTP_TOKEN="$(openssl rand -hex 32)"
./target/release/mla mcp-http --config ./mla.json
```

> トークン値はログ・Git・ドキュメント・チャットへ絶対に出力しないでください。

## 4. 疎通確認

```bash
curl http://127.0.0.1:18000/health
# -> {"status":"ok"}
```

## 5. 最小 MCP 呼出（Python）

```python
import json, os, urllib.request

URL = "http://127.0.0.1:18000/mcp"
TOKEN = os.environ["MLA_HTTP_TOKEN"]

def rpc(method, params=None, req_id=1):
    body = {"jsonrpc": "2.0", "id": req_id, "method": method, "params": params or {}}
    req = urllib.request.Request(
        URL,
        data=json.dumps(body).encode("utf-8"),
        headers={"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=15) as r:
        return json.loads(r.read().decode("utf-8"))

print("tools:", len(rpc("tools/list")["result"]["tools"]))  # 16
print("status:", rpc("tools/call", {"name": "mla_status", "arguments": {}})["result"]["structuredContent"])
# テキスト読み出し例: output_format="utf8" (auto / base64 / bytes も選択可)
# rpc("tools/call", {"name": "mla_read", "arguments": {"sha": "<sha>", "start": 0, "end": 512, "resolution": "RAW", "output_format": "utf8"}})
```

## 6. 次の資料

- [日本語正式利用マニュアル (`MLA_USER_MANUAL_JA.md`)](MLA_USER_MANUAL_JA.md)
- [English Official User Manual (`MLA_USER_MANUAL_EN.md`)](MLA_USER_MANUAL_EN.md)
- [AI向け利用規約 (`MLA_AI_USAGE_GUIDE.md`)](MLA_AI_USAGE_GUIDE.md)
- [全16ツールAPIリファレンス (`MLA_MCP_API_REFERENCE.md`)](MLA_MCP_API_REFERENCE.md)
