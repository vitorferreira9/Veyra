<#
.SYNOPSIS
  Mede o som de uma sala nesta máquina: atraso real, falhas e sincronia com o vídeo.
.DESCRIPTION
  A fonte toca um tom quase inaudível. O comando `listen` captura a fonte e o espectador
  ao mesmo tempo e compara o começo de cada tom.
.EXAMPLE
  .\scripts\test-sound.ps1
.EXAMPLE
  .\scripts\test-sound.ps1 -Extra '--simulate-loss 3'
#>
param(
    [int]$Seconds = 20,
    [string]$Name = 'som',
    # Rede simulada no anfitrião
    [string]$Extra = '',
    # Compartilha o monitor. Aqui o espectador está no mesmo PC e é capturado de novo: o eco é
    # esperado, e o volume menor o faz sumir aos poucos
    [switch]$Monitor,
    # Silêncio total entre os tons, para testar o recomeço do som
    [switch]$Silence,
    [string]$Exe = 'target\release\veyra-poc.exe'
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$env:NO_COLOR = '1'
$root = Split-Path $PSScriptRoot
$exe = Join-Path $root $Exe
if (-not (Test-Path $exe)) { throw 'Compile antes: cargo build --release' }
$out = Join-Path $root "reports\tmp\$Name"
New-Item -ItemType Directory -Force $out | Out-Null
Get-ChildItem $out -File | Where-Object Extension -in '.txt', '.err', '.code' | Remove-Item
$exchange = Join-Path $out 'troca'
if (Test-Path $exchange) { Remove-Item -Recurse $exchange }
New-Item -ItemType Directory $exchange | Out-Null

$title = "veyra-som-$PID"
$started = @()
function Start-Poc([string]$Arguments, [string]$Log) {
    $p = Start-Process $exe $Arguments -PassThru -NoNewWindow -RedirectStandardOutput "$out\$Log.txt" -RedirectStandardError "$out\$Log.err"
    $null = $p.Handle
    $script:started += $p
    $p
}
try {
    $source = Start-Poc "pattern --title $title --beep $(if ($Silence) { '--beep-silence' }) --duration $($Seconds + 15) --report `"$out\padrao.txt`"" 'fonte'
    Start-Sleep -Seconds 1
    $what = if ($Monitor) { '--monitor 0' } else { "--window $title" }
    $null = Start-Poc "host $what --exchange `"$exchange`" --duration $($Seconds + 8) $Extra" 'host'
    $viewer = Start-Poc "view --exchange `"$exchange`" --duration $($Seconds + 6) $(if ($Monitor) { '--volume 0.8' })" 'espectador'
    Start-Sleep -Seconds 4
    $listen = Start-Poc "listen --source $($source.Id) --viewer $($viewer.Id) --duration $Seconds" 'medida'
    if (-not $listen.WaitForExit(($Seconds + 15) * 1000)) { throw 'a medição não terminou' }
}
finally {
    foreach ($p in $started) { if (-not $p.HasExited) { Stop-Process -Id $p.Id } }
}
Get-Content "$out\medida.txt", "$out\medida.err" -Encoding utf8
'Último relatório do espectador:'
Get-Content "$out\espectador.txt" -Encoding utf8 | Where-Object { $_ -match 'FPS' } | Select-Object -Last 1
Get-Content "$out\host.err", "$out\espectador.err", "$out\fonte.err" -Encoding utf8 | Where-Object { $_ -match 'WARN|ERROR|som|tom' }
