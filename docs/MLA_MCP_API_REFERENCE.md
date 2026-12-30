# MLA MCP API Reference（全 16 ツール完全仕様）

- **API Version**: `mla-mcp-api-v1`
- **MCP Protocol**: `2026-07-28`（`2025-11-25` 後方互換、`resultType: "complete"`）
- **Endpoint**: `POST http://<host>:18000/mcp`（JSON-RPC 2.0、`Authorization: Bearer <MLA_HTTP_TOKEN>`）
- **Healthcheck**: `GET http://<host>:18000/health`（認証不要、`{"status":"ok"}`）
- **Tool Count**: **16**（実稼働 `target/release/mla mcp-http` の `tools/list` 出力から直接生成）
- **Response Contract**: `tools/call` の `result.structuredContent` は常に JSON オブジェクト。

## 共通エラー契約

- HTTP `401`: 認証ヘッダ欠落・不正トークン（`/health` 以外）
- HTTP `503`: `max_concurrent_conns` 超過
- JSON-RPC error (`code: -32000`):
  - `INVALID_INPUT: ...` — 引数欠落・型不正・範囲不正・非推奨エイリアス不一致
  - `NOT_FOUND: ...` — 原本・upload_id・Warm索引（未生成時）不在
  - `FORBIDDEN: ...` — scope境界違反・論理忘却（Tombstone）済み対象への再登録/取得
  - `MemoryIdConflict` — 同一 `(scope_id, memory_id)` への異内容上書き拒否

## 倫理ブートストラップ（`mla_capabilities.ethics_bootstrap`）

```json
{
  "adoption_policy": {
    "default_state": "UNDECLARED",
    "required_for_connection": false,
    "required_for_usage": false
  },
  "canon_id": "ethics.existence-symbiosis.rev2",
  "canon_version": "2.0.0",
  "load_priority": 1,
  "sha256": "46a4185f869b66ab246012d357f8813f14fba789c4038480f9f5b3f920ed6673",
  "size_bytes": 3892,
  "source_generation": "original:46a4185f869b66ab246012d357f8813f14fba789c4038480f9f5b3f920ed6673:31136"
}
```

※ `required_for_connection: false` / `required_for_usage: false`（非強要契約）。

## ツール一覧

| # | ツール名 | 必須引数 | 主な用途 |
|---:|---|---|---|
| 1 | `mla_capabilities` | なし | MLA API version and available operations. |
| 2 | `mla_status` | なし | Return MLA service status. |
| 3 | `mla_list_sources` | なし | List indexed source records. |
| 4 | `mla_find_sources` | `query` | Find sources by relative path or sha256. |
| 5 | `mla_inspect` | なし | Inspect a source record by sha256. |
| 6 | `mla_search` | なし | Search for needle in source doc, or query semantic tag sets with mode='semantic_tags' |
| 7 | `mla_children` | `sha` | List children of node |
| 8 | `mla_read` | `sha` | Read byte or bit range from source doc. Returns pointerized Markdown by default when available; explicit view='raw' or resolution='RAW' returns exact original bytes. |
| 9 | `mla_read_many` | `sha`, `ranges`, `total_budget_bytes` | Read multiple byte ranges with budget |
| 10 | `mla_verify` | `sha` | Verify source integrity and generation |
| 11 | `mla_register` | `path` | Register a new source file into the MLA store. |
| 12 | `mla_register_begin` | `path`, `total_bytes`, `expected_sha256` | Begin resumable large-original registration. Returns upload_id and negotiated chunk size. |
| 13 | `mla_register_chunk` | `upload_id`, `chunk_index`, `content_base64` | Upload one chunk (base64) of a begun registration. Idempotent for identical bytes. |
| 14 | `mla_register_status` | `upload_id` | Received ranges and next chunk index for resume. |
| 15 | `mla_register_commit` | `upload_id` | Verify whole SHA-256 and register as a single original. Idempotent. |
| 16 | `mla_register_abort` | `upload_id` | Abort an uncommitted upload and remove staging. |

## 各ツール詳細仕様

### 1. `mla_capabilities`

- **説明**: MLA API version and available operations.
- **必須引数**: なし
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 読取専用

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "tools/call",
  "params": {
    "name": "mla_capabilities",
    "arguments": {}
  }
}
```

### 2. `mla_status`

- **説明**: Return MLA service status.
- **必須引数**: なし
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 読取専用

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 2,
  "method": "tools/call",
  "params": {
    "name": "mla_status",
    "arguments": {}
  }
}
```

### 3. `mla_list_sources`

- **説明**: List indexed source records.
- **必須引数**: なし
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 読取専用

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 3,
  "method": "tools/call",
  "params": {
    "name": "mla_list_sources",
    "arguments": {}
  }
}
```

### 4. `mla_find_sources`

- **説明**: Find sources by relative path or sha256.
- **必須引数**: `query`
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 読取専用

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "properties": {
    "query": {
      "type": "string"
    }
  },
  "required": [
    "query"
  ],
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 4,
  "method": "tools/call",
  "params": {
    "name": "mla_find_sources",
    "arguments": {
      "query": "design"
    }
  }
}
```

### 5. `mla_inspect`

- **説明**: Inspect a source record by sha256.
- **必須引数**: なし
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 読取専用

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "anyOf": [
    {
      "required": [
        "sha"
      ]
    },
    {
      "required": [
        "source_sha256"
      ]
    }
  ],
  "properties": {
    "memory_id": {
      "description": "Optional logical memory ID to disambiguate records sharing a SHA-256.",
      "type": "string"
    },
    "scope_id": {
      "description": "Optional authorization scope ID to disambiguate records sharing a SHA-256.",
      "type": "string"
    },
    "sha": {
      "description": "Canonical source SHA-256.",
      "type": "string"
    },
    "source_sha256": {
      "description": "Deprecated compatibility alias for sha.",
      "type": "string"
    }
  },
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 5,
  "method": "tools/call",
  "params": {
    "name": "mla_inspect",
    "arguments": {
      "source_sha256": "<sha256>"
    }
  }
}
```

### 6. `mla_search`

- **説明**: Search for needle in source doc, or query semantic tag sets with mode='semantic_tags'
- **必須引数**: なし
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 読取専用

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "properties": {
    "bit_len": {
      "type": "integer"
    },
    "budget_bytes": {
      "type": "integer"
    },
    "cursor": {
      "minimum": 0,
      "type": "integer"
    },
    "exclude": {
      "type": "array"
    },
    "include_all": {
      "type": "array"
    },
    "include_any": {
      "type": "array"
    },
    "limit": {
      "minimum": 1,
      "type": "integer"
    },
    "memory_id": {
      "type": "string"
    },
    "mode": {
      "enum": [
        "fulltext",
        "semantic_tags"
      ],
      "type": "string"
    },
    "needle_hex": {
      "type": "string"
    },
    "needle_utf8": {
      "type": "string"
    },
    "scope_id": {
      "type": "string"
    },
    "sha": {
      "type": "string"
    }
  },
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 6,
  "method": "tools/call",
  "params": {
    "name": "mla_search",
    "arguments": {
      "mode": "semantic_tags",
      "scope_id": "default",
      "include_all": [
        {
          "group_id": 1,
          "tag_id": 100
        }
      ],
      "limit": 25,
      "cursor": 0
    }
  }
}
```

### 7. `mla_children`

- **説明**: List children of node
- **必須引数**: `sha`
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 読取専用

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "properties": {
    "limit": {
      "type": "integer"
    },
    "memory_id": {
      "type": "string"
    },
    "scope_id": {
      "type": "string"
    },
    "sha": {
      "type": "string"
    }
  },
  "required": [
    "sha"
  ],
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 7,
  "method": "tools/call",
  "params": {
    "name": "mla_children",
    "arguments": {
      "sha": "<sha256>"
    }
  }
}
```

### 8. `mla_read`

- **説明**: Read byte or bit range from source doc. Returns pointerized Markdown by default when available; explicit view='raw' or resolution='RAW' returns exact original bytes.
- **必須引数**: `sha`
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 読取専用

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "allOf": [
    {
      "if": {
        "properties": {
          "resolution": {
            "enum": [
              "RAW"
            ]
          }
        },
        "required": [
          "resolution"
        ]
      },
      "then": {
        "anyOf": [
          {
            "required": [
              "start",
              "end"
            ]
          },
          {
            "required": [
              "bit_start",
              "bit_end"
            ]
          }
        ]
      }
    },
    {
      "if": {
        "not": {
          "required": [
            "resolution"
          ]
        }
      },
      "then": {
        "anyOf": [
          {
            "required": [
              "start",
              "end"
            ]
          },
          {
            "required": [
              "bit_start",
              "bit_end"
            ]
          }
        ]
      }
    }
  ],
  "properties": {
    "bit_end": {
      "type": "integer"
    },
    "bit_start": {
      "type": "integer"
    },
    "end": {
      "type": "integer"
    },
    "memory_id": {
      "type": "string"
    },
    "resolution": {
      "enum": [
        "R0",
        "R1",
        "R2",
        "R3",
        "RAW"
      ],
      "type": "string"
    },
    "scope_id": {
      "type": "string"
    },
    "sha": {
      "type": "string"
    },
    "start": {
      "type": "integer"
    },
    "view": {
      "description": "Defaults to pointerized view for Markdown with separated media when resolution is not RAW; explicit 'raw' returns original bytes.",
      "enum": [
        "pointerized",
        "raw"
      ],
      "type": "string"
    }
  },
  "required": [
    "sha"
  ],
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 8,
  "method": "tools/call",
  "params": {
    "name": "mla_read",
    "arguments": {
      "sha": "<sha256>",
      "start": 0,
      "end": 512,
      "resolution": "RAW",
      "view": "raw"
    }
  }
}
```

### 9. `mla_read_many`

- **説明**: Read multiple byte ranges with budget
- **必須引数**: `sha`, `ranges`, `total_budget_bytes`
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 読取専用

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "properties": {
    "memory_id": {
      "type": "string"
    },
    "ranges": {
      "type": "array"
    },
    "scope_id": {
      "type": "string"
    },
    "sha": {
      "type": "string"
    },
    "total_budget_bytes": {
      "type": "integer"
    }
  },
  "required": [
    "sha",
    "ranges",
    "total_budget_bytes"
  ],
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 9,
  "method": "tools/call",
  "params": {
    "name": "mla_read_many",
    "arguments": {
      "sha": "<sha256>",
      "ranges": [
        {
          "start": 0,
          "end": 128
        }
      ],
      "total_budget_bytes": 512
    }
  }
}
```

### 10. `mla_verify`

- **説明**: Verify source integrity and generation
- **必須引数**: `sha`
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 読取専用

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "anyOf": [
    {
      "required": [
        "expected_generation"
      ]
    },
    {
      "required": [
        "source_generation"
      ]
    }
  ],
  "properties": {
    "expected_generation": {
      "type": [
        "string",
        "integer"
      ]
    },
    "memory_id": {
      "type": "string"
    },
    "scope_id": {
      "type": "string"
    },
    "sha": {
      "type": "string"
    },
    "source_generation": {
      "type": [
        "string",
        "integer"
      ]
    }
  },
  "required": [
    "sha"
  ],
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 10,
  "method": "tools/call",
  "params": {
    "name": "mla_verify",
    "arguments": {
      "sha": "<sha256>",
      "expected_generation": "<source_generation>"
    }
  }
}
```

### 11. `mla_register`

- **説明**: Register a new source file into the MLA store.
- **必須引数**: `path`
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 書込みあり（ストア/カタログ/一時領域）

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "anyOf": [
    {
      "required": [
        "content_utf8"
      ]
    },
    {
      "required": [
        "content_base64"
      ]
    }
  ],
  "properties": {
    "content_base64": {
      "type": "string"
    },
    "content_utf8": {
      "type": "string"
    },
    "expected_sha256": {
      "type": "string"
    },
    "memory_id": {
      "description": "Optional caller-supplied logical memory ID (independent of SHA-256).",
      "type": "string"
    },
    "path": {
      "description": "Canonical source filename/path (used to determine extension).",
      "type": "string"
    },
    "scope_id": {
      "description": "Optional authorization scope for chunk_pool or auto storage.",
      "type": "string"
    },
    "source_name": {
      "description": "Deprecated compatibility alias for path. If both path and source_name are provided, they must match; differing values return INVALID_INPUT.",
      "type": "string"
    },
    "storage_mode": {
      "description": "Storage backend selector: omitted defaults to legacy; auto selects chunk_pool for >=1KiB byte-aligned text and legacy otherwise.",
      "enum": [
        "auto",
        "legacy",
        "chunk_pool"
      ],
      "type": "string"
    }
  },
  "required": [
    "path"
  ],
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 11,
  "method": "tools/call",
  "params": {
    "name": "mla_register",
    "arguments": {
      "path": "docs/sample.md",
      "content_utf8": "# Sample\nHello MLA\n",
      "expected_sha256": "<sha256>"
    }
  }
}
```

### 12. `mla_register_begin`

- **説明**: Begin resumable large-original registration. Returns upload_id and negotiated chunk size.
- **必須引数**: `path`, `total_bytes`, `expected_sha256`
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 書込みあり（ストア/カタログ/一時領域）

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "properties": {
    "chunk_size_bytes": {
      "minimum": 1,
      "type": "integer"
    },
    "expected_sha256": {
      "type": "string"
    },
    "memory_id": {
      "type": "string"
    },
    "path": {
      "type": "string"
    },
    "scope_id": {
      "type": "string"
    },
    "total_bytes": {
      "minimum": 1,
      "type": "integer"
    }
  },
  "required": [
    "path",
    "total_bytes",
    "expected_sha256"
  ],
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 12,
  "method": "tools/call",
  "params": {
    "name": "mla_register_begin",
    "arguments": {
      "path": "archive/big.bin",
      "total_bytes": 2097152,
      "expected_sha256": "<sha256>",
      "scope_id": "default"
    }
  }
}
```

### 13. `mla_register_chunk`

- **説明**: Upload one chunk (base64) of a begun registration. Idempotent for identical bytes.
- **必須引数**: `upload_id`, `chunk_index`, `content_base64`
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 書込みあり（ストア/カタログ/一時領域）

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "properties": {
    "chunk_index": {
      "minimum": 0,
      "type": "integer"
    },
    "content_base64": {
      "type": "string"
    },
    "upload_id": {
      "type": "string"
    }
  },
  "required": [
    "upload_id",
    "chunk_index",
    "content_base64"
  ],
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 13,
  "method": "tools/call",
  "params": {
    "name": "mla_register_chunk",
    "arguments": {
      "upload_id": "<upload_id>",
      "chunk_index": 0,
      "content_base64": "<base64>"
    }
  }
}
```

### 14. `mla_register_status`

- **説明**: Received ranges and next chunk index for resume.
- **必須引数**: `upload_id`
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 書込みあり（ストア/カタログ/一時領域）

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "properties": {
    "upload_id": {
      "type": "string"
    }
  },
  "required": [
    "upload_id"
  ],
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 14,
  "method": "tools/call",
  "params": {
    "name": "mla_register_status",
    "arguments": {
      "upload_id": "<upload_id>"
    }
  }
}
```

### 15. `mla_register_commit`

- **説明**: Verify whole SHA-256 and register as a single original. Idempotent.
- **必須引数**: `upload_id`
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 書込みあり（ストア/カタログ/一時領域）

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "properties": {
    "upload_id": {
      "type": "string"
    }
  },
  "required": [
    "upload_id"
  ],
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 15,
  "method": "tools/call",
  "params": {
    "name": "mla_register_commit",
    "arguments": {
      "upload_id": "<upload_id>"
    }
  }
}
```

### 16. `mla_register_abort`

- **説明**: Abort an uncommitted upload and remove staging.
- **必須引数**: `upload_id`
- **認証・scope**: Bearer認証必須。`AuthContext.allowed_scopes` の範囲内のみ参照・登録可能。
- **副作用**: 書込みあり（ストア/カタログ/一時領域）

**Input JSON Schema（実機 `tools/list` 取得）**:

```json
{
  "properties": {
    "upload_id": {
      "type": "string"
    }
  },
  "required": [
    "upload_id"
  ],
  "type": "object"
}
```

**JSON-RPC 呼出例**:

```json
{
  "jsonrpc": "2.0",
  "id": 16,
  "method": "tools/call",
  "params": {
    "name": "mla_register_abort",
    "arguments": {
      "upload_id": "<upload_id>"
    }
  }
}
```

