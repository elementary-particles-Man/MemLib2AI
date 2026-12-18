# PIA 運用手順 (Operations)

## Windows 特有の停止・再起動手順

### 1. 停止手順
`scripts/pia-startup.ps1` は異常終了時に自動再起動するループ構造になっています。完全に停止する場合は、**タスクスケジューラ（またはラッパープロセス）を先に停止**してから `pig.exe` を停止してください。

```powershell
# 1. タスクスケジューラから停止
Stop-ScheduledTask -TaskName "PIA-HTTP-MCP"

# 2. 残存する pig プロセスを停止
Stop-Process -Name "pig" -Force -ErrorAction SilentlyContinue
```

### 2. 再起動手順
```powershell
Stop-ScheduledTask -TaskName "PIA-HTTP-MCP"
Stop-Process -Name "pig" -Force -ErrorAction SilentlyContinue
Start-ScheduledTask -TaskName "PIA-HTTP-MCP"
```

### 3. ログ確認
```powershell
Get-Content "T:\Develop\COSM-BRG-ECO\PageIndex2GPT\logs\pia-http.log" -Tail 50 -Wait
```
