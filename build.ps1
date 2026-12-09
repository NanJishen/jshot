# 遇到错误立即停止执行
$ErrorActionPreference = "Stop"

# 切换到脚本所在的目录（确保无论从哪里运行都能找到文件）
Set-Location $PSScriptRoot

Write-Host "正在更新文件时间戳..." -ForegroundColor Cyan
$now = Get-Date

# 更新 src 和 assets 目录下所有文件的时间戳（如果目录存在）
$targetDirs = @("src", "assets") | Where-Object { Test-Path $_ }
if ($targetDirs.Count -gt 0) {
    Get-ChildItem -Recurse -Path $targetDirs -File | ForEach-Object { 
        $_.LastWriteTime = $now 
    }
}

# 更新 Cargo.toml 和 build.rs 的时间戳（如果文件存在）
foreach ($file in @("Cargo.toml", "build.rs")) {
    if (Test-Path $file) {
        (Get-Item $file).LastWriteTime = $now
    }
}

Write-Host "开始执行 Cargo Release 构建..." -ForegroundColor Green
cargo build --locked --release