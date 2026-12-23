<#
.SYNOPSIS
  Testa o pipeline completo nesta máquina: dois processos, WebRTC real e uma janela sintética como fonte.
.EXAMPLE
  .\scripts\test-loopback.ps1 -Seconds 20 -Fps 60 -Resolution 1080p -Encoder auto
#>
param(
    [int]$Seconds = 20,
    [int]$Fps = 60,
    [string]$Resolution = '1080p',
    [ValidateSet('auto', 'hardware', 'software')][string]$Encoder = 'auto',
    [ValidateSet('quality', 'balanced', 'saver')][string]$Profile = 'balanced',
    [string]$Name = 'loopback',
    [int]$SourceFps = 60,
    # Argumentos extras do host, por exemplo '--simulate-loss 3'
    [string]$HostExtra = '',
    [int]$Tail = 6
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$env:NO_COLOR = '1'
$root = Split-Path $PSScriptRoot
$exe = Join-Path $root 'target\release\veyra-poc.exe'
if (-not (Test-Path $exe)) { throw 'Compile antes: cargo build --release' }

$out = Join-Path $root "reports\tmp\$Name"
New-Item -ItemType Directory -Force $out | Out-Null
foreach ($f in 'offer.txt', 'answer.txt') { Remove-Item (Join-Path $out $f) -ErrorAction SilentlyContinue }

$title = "veyra-teste-$Name-$PID"
$started = @()
try {
    $started += Start-Process $exe "pattern --title $title --fps $SourceFps --duration $($Seconds + 20) --report `"$out\pattern.txt`"" -PassThru -NoNewWindow
    Start-Sleep -Seconds 2
    $hostArgs = "host --window $title --fps $Fps --resolution $Resolution --encoder $Encoder --profile $Profile --duration $Seconds --exchange `"$out`" --report `"$out\host.jsonl`" $HostExtra"
    $viewArgs = "view --duration $Seconds --exchange `"$out`" --report `"$out\view.jsonl`" --snapshot `"$out\frame.bmp`""
    $started += $h = Start-Process $exe $hostArgs -PassThru -NoNewWindow -RedirectStandardOutput "$out\host.txt" -RedirectStandardError "$out\host.err"
    $started += $v = Start-Process $exe $viewArgs -PassThru -NoNewWindow -RedirectStandardOutput "$out\view.txt" -RedirectStandardError "$out\view.err"
    # Guardar o handle agora permite ler ExitCode depois.
    $null = $h.Handle, $v.Handle
    foreach ($p in $h, $v) { if (-not $p.WaitForExit(($Seconds + 30) * 1000)) { throw "processo $($p.Id) não terminou" } }
    "saída: host=$($h.ExitCode) view=$($v.ExitCode)"
}
finally {
    foreach ($p in $started) { if (-not $p.HasExited) { Stop-Process -Id $p.Id } }
}
Get-Content "$out\host.err", "$out\view.err" -Encoding utf8
'--- FONTE'; Get-Content "$out\pattern.txt" -Encoding utf8 | Select-Object -Last 2
'--- HOST'; Get-Content "$out\host.txt" -Encoding utf8 | Select-Object -Last $Tail
'--- VIEW'; Get-Content "$out\view.txt" -Encoding utf8 | Select-Object -Last $Tail
