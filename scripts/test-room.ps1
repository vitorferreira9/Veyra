<#
.SYNOPSIS
  Testa uma sala nesta máquina: um anfitrião e vários espectadores, cada um com identidade própria.
.NOTES
  Com 4 espectadores no mesmo PC, a GPU AMD pode parar por 1 s ao decodificar. Veja docs/PERFORMANCE.md.
.EXAMPLE
  .\scripts\test-room.ps1 -Viewers 3 -Seconds 15
.EXAMPLE
  .\scripts\test-room.ps1 -Name queda -Viewers 1 -Seconds 25 -HostExtra '--simulate-outage 5:30'
#>
param(
    [ValidateRange(1, 6)][int]$Viewers = 3,
    [int]$Seconds = 15,
    [string]$Name = 'sala',
    # Entra pela lista da rede local em vez de usar o convite
    [switch]$Lan,
    # Encontro pela DHT real e vídeo só pelo caminho direto da internet. Consulta computadores públicos
    [switch]$Internet,
    [string]$HostExtra = '',
    # Rede simulada só do último espectador
    [string]$LastViewerExtra = '',
    # Derruba o processo do primeiro espectador neste segundo e o abre de novo
    [int]$KillViewerAt = 0
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$env:NO_COLOR = '1'
$root = Split-Path $PSScriptRoot
if ($Internet) {
    $HostExtra += ' --test-only-internet'
    $LastViewerExtra += ' --test-only-internet'
}
$exe = Join-Path $root 'target\release\veyra-poc.exe'
if (-not (Test-Path $exe)) { throw 'Compile antes: cargo build --release' }
$out = Join-Path $root "reports\tmp\$Name"
New-Item -ItemType Directory -Force $out | Out-Null
Get-ChildItem $out -File | Where-Object Extension -in '.txt', '.err', '.jsonl' | Remove-Item

$title = "veyra-teste-$Name-$PID"
$room = "Teste-$Name-$PID"
$started = @()
function Start-Poc([string]$Arguments, [string]$Log) {
    $p = Start-Process $exe $Arguments -PassThru -NoNewWindow -RedirectStandardOutput "$out\$Log.txt" -RedirectStandardError "$out\$Log.err"
    # Guardar o handle agora permite ler ExitCode depois.
    $null = $p.Handle
    $script:started += $p
    $p
}
function Start-Viewer([int]$Index, [string]$Log, [int]$Duration) {
    $target = if ($Lan) { "--lan $room" } else { $invite }
    Start-Poc "join $target --data `"$out\dados-v$Index`" --name Espectador$Index --duration $Duration --report `"$out\$Log.jsonl`" $(if ($Index -eq $Viewers) { $LastViewerExtra } elseif ($Internet) { '--test-only-internet' })" $Log
}
try {
    $null = Start-Poc "pattern --title $title --beep --fps 60 --duration $($Seconds + 30) --report `"$out\padrao.txt`"" 'fonte'
    Start-Sleep -Seconds 1
    $visible = if ($Lan) { '--visible' } else { '' }
    $h = Start-Poc "room $room $visible --test-accept-all --window $title --data `"$out\dados-host`" --name Anfitriao --duration $($Seconds + 4) --report `"$out\host.jsonl`" $HostExtra" 'host'
    $invite = $null
    foreach ($i in 1..100) {
        $invite = Select-String -Path "$out\host.txt" -Pattern 'VEYRA2\.\S+' -ErrorAction SilentlyContinue | ForEach-Object { $_.Matches[0].Value } | Select-Object -First 1
        if ($invite) { break }
        Start-Sleep -Milliseconds 100
    }
    if (-not $invite) { throw 'o anfitrião não gerou convite' }
    $all = foreach ($i in 1..$Viewers) { Start-Viewer $i "v$i" $Seconds }
    if ($KillViewerAt) {
        Start-Sleep -Seconds $KillViewerAt
        Stop-Process -Id @($all)[0].Id
        $all = @($all | Select-Object -Skip 1) + (Start-Viewer 1 'v1b' ($Seconds - $KillViewerAt))
    }
    foreach ($p in @($all) + $h) {
        if (-not $p.WaitForExit(($Seconds + 30) * 1000)) { throw "processo $($p.Id) não terminou" }
        "saída $($p.Id): $($p.ExitCode)"
    }
}
finally {
    foreach ($p in $started) { if (-not $p.HasExited) { Stop-Process -Id $p.Id } }
}
Get-ChildItem $out -Filter '*.txt' | Where-Object BaseName -ne 'padrao' | ForEach-Object {
    "--- $($_.BaseName)"
    Get-Content $_.FullName -Encoding utf8 | Where-Object { $_ -and $_ -notmatch 'VEYRA2|FPS' }
    Get-Content ($_.FullName -replace 'txt$', 'err') -Encoding utf8
}
