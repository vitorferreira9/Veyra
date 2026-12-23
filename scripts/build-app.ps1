<#
.SYNOPSIS
  Compila o aplicativo Veyra. Com -Installer, gera também o instalador.
.EXAMPLE
  .\scripts\build-app.ps1 -Installer
#>
param([switch]$Installer)
$ErrorActionPreference = 'Stop'
# O SDK mais novo da máquina pode não ter o rc.exe, e a busca automática não tenta os outros.
if (-not $env:RC_x86_64_pc_windows_msvc) {
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    $rc = Get-ChildItem $kits -Directory -Filter '10.*' | Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName 'x64\rc.exe' } | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $rc) { throw 'Instale o SDK do Windows: falta o rc.exe.' }
    $env:RC_x86_64_pc_windows_msvc = $rc
}
Push-Location (Join-Path (Split-Path $PSScriptRoot) 'apps\desktop')
try {
    if (-not (Test-Path 'node_modules')) { npm ci; if ($LASTEXITCODE) { throw 'npm ci falhou' } }
    if ($Installer) { npx tauri build } else { npx tauri build --no-bundle }
    if ($LASTEXITCODE) { throw 'a compilação falhou' }
}
finally { Pop-Location }
