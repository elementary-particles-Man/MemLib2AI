<#
.SYNOPSIS
    MLA HTTP MCP サーバー (mla mcp-http) Windows 常駐起動スクリプト
.DESCRIPTION
    mcp-http を起動し、標準出力/エラー出力をログへ記録します。
    異常終了時は一定時間待機後に自動再起動します。
    停止するには、対象プロセスまたはタスクスケジューラのタスクを停止してください。
#>
param(
    [string]$PigExe = "T:\Develop\COSM-BRG-ECO\MemLib2AI\target\release\mla.exe",
    [string]$ConfigPath = "T:\Develop\COSM-BRG-ECO\MemLib2AI\mla-config.json",
    [string]$LogDir = "T:\Develop\COSM-BRG-ECO\MemLib2AI\logs",
    [int]$RestartDelaySec = 5
)

if (-not (Test-Path $LogDir)) {
    New-Item -ItemType Directory -Path $LogDir -Force | Out-Null
}

$LogFile = Join-Path $LogDir "mla-http.log"

Write-Output "[MLA] Starting mcp-http supervisor. Stop via Task Scheduler or Stop-Process -Name mla"
Add-Content -Path $LogFile -Value "$(Get-Date -Format o) [INFO] Supervisor started (Config: $ConfigPath)"

while ($true) {
    try {
        Add-Content -Path $LogFile -Value "$(Get-Date -Format o) [INFO] Launching $PigExe mcp-http --config $ConfigPath"
        & $PigExe mcp-http --config $ConfigPath *>> $LogFile
        $code = $LASTEXITCODE
        Add-Content -Path $LogFile -Value "$(Get-Date -Format o) [WARN] mla mcp-http exited with code $code. Restarting in ${RestartDelaySec}s..."
    } catch {
        Add-Content -Path $LogFile -Value "$(Get-Date -Format o) [ERROR] $($_.Exception.Message). Restarting in ${RestartDelaySec}s..."
    }
    Start-Sleep -Seconds $RestartDelaySec
}
