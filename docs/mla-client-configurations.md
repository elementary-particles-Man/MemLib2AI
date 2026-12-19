# MLA Client Configurations

This document provides connection configuration examples for the MLA MCP server across various clients. It covers both stdio and Streamable HTTP transport modes.

## Transport Modes Overview

### stdio Mode
- **Command**: `mla mcp-server --root <ROOT>`
- **Use case**: Local development, direct process communication
- **Security**: Relies on filesystem permissions and process isolation

### Streamable HTTP Mode
- **Endpoint**: `http://127.0.0.1:18130/mcp`
- **Authentication**: Bearer token via `Authorization: Bearer <TOKEN>` header
- **Use case**: Remote access, multi-client scenarios, production deployments

## Client-Specific Configurations

### CODEX

#### stdio Configuration
```json
{
  "mcpServers": {
    "mla": {
      "command": "mla",
      "args": ["mcp-server", "--root", "/path/to/your/project"]
    }
  }
}
```

#### Streamable HTTP Configuration
```json
{
  "mcpServers": {
    "mla": {
      "url": "http://127.0.0.1:18130/mcp",
      "headers": {
        "Authorization": "Bearer <TOKEN>"
      }
    }
  }
}
```

### Gemini CLI

#### stdio Configuration
```json
{
  "mcpServers": {
    "mla": {
      "command": "mla",
      "args": ["mcp-server", "--root", "/path/to/your/project"]
    }
  }
}
```

#### Streamable HTTP Configuration
```json
{
  "mcpServers": {
    "mla": {
      "url": "http://127.0.0.1:18130/mcp",
      "headers": {
        "Authorization": "Bearer <TOKEN>"
      }
    }
  }
}
```

### Claude Desktop

#### stdio Configuration
Add to your `claude_desktop_config.json` file:
```json
{
  "mcpServers": {
    "mla": {
      "command": "mla",
      "args": ["mcp-server", "--root", "/path/to/your/project"]
    }
  }
}
```

#### Streamable HTTP Configuration
Add to your `claude_desktop_config.json` file:
```json
{
  "mcpServers": {
    "mla": {
      "url": "http://127.0.0.1:18130/mcp",
      "headers": {
        "Authorization": "Bearer <TOKEN>"
      }
    }
  }
}
```

### ChatGPT Plugin

#### stdio Configuration
Configure in your plugin settings:
```json
{
  "mcpServers": {
    "mla": {
      "command": "mla",
      "args": ["mcp-server", "--root", "/path/to/your/project"]
    }
  }
}
```

#### Streamable HTTP Configuration
Configure in your plugin settings:
```json
{
  "mcpServers": {
    "mla": {
      "url": "http://127.0.0.1:18130/mcp",
      "headers": {
        "Authorization": "Bearer <TOKEN>"
      }
    }
  }
}
```

## Security Notes

- Replace `<TOKEN>` with your actual authentication token when using Streamable HTTP mode
- Ensure the `--root` path points to a valid project directory for stdio mode
- Use HTTPS in production environments for Streamable HTTP connections
- Store tokens securely (environment variables, secret managers) rather than hardcoding them

## Troubleshooting

If you encounter connection issues:
1. Verify the MLA server is running and accessible
2. Check that your token has the necessary permissions
3. Ensure network connectivity between client and server
4. Review logs for detailed error messages
