param(
    [string]$File = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($File)) {
    $telemetryDir = Join-Path $PSScriptRoot "telemetry"
    if (-not (Test-Path $telemetryDir)) {
        Write-Error "No existe la carpeta '$telemetryDir'. Ejecuta una sesion con '.\run-host.ps1 -Telemetry' primero."
        exit 1
    }
    $latest = Get-ChildItem -Path $telemetryDir -Filter "session-*.jsonl" |
        Sort-Object LastWriteTime -Descending |
        Select-Object -First 1
    if ($null -eq $latest) {
        Write-Error "No se encontraron archivos session-*.jsonl en '$telemetryDir'."
        exit 1
    }
    $File = $latest.FullName
}

if (-not (Test-Path $File)) {
    Write-Error "Archivo no encontrado: $File"
    exit 1
}

function Get-StatSummary {
    param([double[]]$Values)
    $arr = @($Values)
    if ($arr.Count -eq 0) {
        return [pscustomobject]@{ Count = 0; Avg = 0.0; Min = 0.0; P50 = 0.0; P95 = 0.0; Max = 0.0 }
    }
    $sorted = @($arr | Sort-Object)
    $n = $sorted.Count
    $sum = 0.0
    foreach ($v in $sorted) { $sum += $v }
    $p50Idx = [Math]::Min($n - 1, [Math]::Max(0, [int][Math]::Round(($n - 1) * 0.50)))
    $p95Idx = [Math]::Min($n - 1, [Math]::Max(0, [int][Math]::Round(($n - 1) * 0.95)))
    return [pscustomobject]@{
        Count = $n
        Avg   = [Math]::Round($sum / $n, 2)
        Min   = [Math]::Round($sorted[0], 2)
        P50   = [Math]::Round($sorted[$p50Idx], 2)
        P95   = [Math]::Round($sorted[$p95Idx], 2)
        Max   = [Math]::Round($sorted[$n - 1], 2)
    }
}

$sessionStart = $null
$hostTicks = New-Object System.Collections.Generic.List[object]
$clientTicks = New-Object System.Collections.Generic.List[object]

foreach ($line in Get-Content -Path $File -Encoding UTF8) {
    if ([string]::IsNullOrWhiteSpace($line)) { continue }
    $obj = $line | ConvertFrom-Json
    switch ($obj.kind) {
        "session_start" { $sessionStart = $obj }
        "host_tick"     { $hostTicks.Add($obj) }
        "client_tick"   { $clientTicks.Add($obj) }
    }
}

Write-Host ""
Write-Host "=================================================================" -ForegroundColor Cyan
Write-Host "  SCREENER TELEMETRY ANALYZER" -ForegroundColor Cyan
Write-Host "  Archivo: $File" -ForegroundColor Gray
Write-Host "=================================================================" -ForegroundColor Cyan

if ($null -ne $sessionStart) {
    $durationS = [Math]::Max($hostTicks.Count, $clientTicks.Count)
    Write-Host ""
    Write-Host "[1] RESUMEN DE SESION" -ForegroundColor Yellow
    Write-Host ("  Host -> Cliente : {0} -> {1}" -f $sessionStart.host_name, $sessionStart.client_ip)
    Write-Host ("  Perfil video    : {0}x{1} @ {2} FPS | {3} kbps | GPU Zero-Copy: {4}" -f `
        $sessionStart.width, $sessionStart.height, $sessionStart.fps, $sessionStart.bitrate_kbps, $sessionStart.gpu_zero_copy)
    Write-Host ("  Duracion aprox  : {0}s (Host ticks: {1}, Client ticks: {2})" -f `
        $durationS, $hostTicks.Count, $clientTicks.Count)
}

$hFps = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.fps })
$hMbps = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.bitrate_mbps })
$hCapP50 = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.capture_ms.p50 })
$hCapP95 = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.capture_ms.p95 })
$hCapMax = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.capture_ms.max })
$hEncP50 = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.encode_ms.p50 })
$hEncP95 = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.encode_ms.p95 })
$hEncMax = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.encode_ms.max })
$hSendP50 = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.send_ms.p50 })
$hSendP95 = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.send_ms.p95 })
$hLoopP95 = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.loop_interval_ms.p95 })
$hLoopMax = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.loop_interval_ms.max })
$hPadPps = Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.gamepad_pps })

$totalNew = ($hostTicks | Measure-Object -Property { $_.host.new_frames } -Sum).Sum
$totalReused = ($hostTicks | Measure-Object -Property { $_.host.reused_frames } -Sum).Sum
$totalIdr = ($hostTicks | Measure-Object -Property { $_.host.idr_frames } -Sum).Sum
$totalIdrFromClient = ($hostTicks | Measure-Object -Property { $_.host.idr_client_requests } -Sum).Sum
$maxDxgiAccum = ($hostTicks | Measure-Object -Property { $_.host.dxgi_accumulated_max } -Maximum).Maximum
$maxIdrKb = ($hostTicks | Measure-Object -Property { $_.host.idr_max_kb } -Maximum).Maximum
$avgFrameKb = (Get-StatSummary ($hostTicks | ForEach-Object { [double]$_.host.frame_kb_avg })).Avg
$maxFrameKb = ($hostTicks | Measure-Object -Property { $_.host.frame_kb_max } -Maximum).Maximum

$reusedPct = if (($totalNew + $totalReused) -gt 0) {
    [Math]::Round(($totalReused * 100.0) / ($totalNew + $totalReused), 1)
} else { 0.0 }

if ($hostTicks.Count -gt 0) {
    Write-Host ""
    Write-Host "[2] HOST PC (DXGI + NVENC + PACING UDP)" -ForegroundColor Yellow
    Write-Host ("  FPS salida      : avg {0} | min {1} | p50 {2}" -f $hFps.Avg, $hFps.Min, $hFps.P50)
    Write-Host ("  Bitrate         : avg {0} Mbps | max {1} Mbps (frame avg {2} KB, max {3} KB)" -f $hMbps.Avg, $hMbps.Max, $avgFrameKb, $maxFrameKb)
    Write-Host ("  Frames DXGI     : nuevos={0}, reutilizados={1} ({2}%), max AccumulatedFrames={3}" -f $totalNew, $totalReused, $reusedPct, $maxDxgiAccum)
    Write-Host ("  Keyframes IDR   : total={0} (pedidos por TV={1}), max IDR={2} KB" -f $totalIdr, $totalIdrFromClient, $maxIdrKb)
    Write-Host ("  Captura (ms)    : p50={0} | p95={1} | max={2}" -f $hCapP50.P50, $hCapP95.P95, $hCapMax.Max)
    Write-Host ("  Encode (ms)     : p50={0} | p95={1} | max={2}" -f $hEncP50.P50, $hEncP95.P95, $hEncMax.Max)
    Write-Host ("  Envio UDP (ms)  : p50={0} | p95={1}" -f $hSendP50.P50, $hSendP95.P95)
    Write-Host ("  Loop pacing (ms): p95={0} | max={1} (objetivo 60fps = 16.67ms)" -f $hLoopP95.P95, $hLoopMax.Max)
    Write-Host ("  Mando Xbox      : avg {0} pkt/s | max {1} pkt/s" -f $hPadPps.Avg, $hPadPps.Max)
}

$cFps = Get-StatSummary ($clientTicks | ForEach-Object { [double]$_.client.decoded_fps })
$cRtt = Get-StatSummary ($clientTicks | ForEach-Object { [double]$_.client.rtt_ms })
$cReP50 = Get-StatSummary ($clientTicks | ForEach-Object { [double]$_.client.reassembly_p50_ms })
$cReP95 = Get-StatSummary ($clientTicks | ForEach-Object { [double]$_.client.reassembly_p95_ms })
$cJitP95 = Get-StatSummary ($clientTicks | ForEach-Object { [double]$_.client.rx_jitter_p95_ms })
$cDecP50 = Get-StatSummary ($clientTicks | ForEach-Object { [double]$_.client.decode_p50_ms })
$cDecP95 = Get-StatSummary ($clientTicks | ForEach-Object { [double]$_.client.decode_p95_ms })
$cDecMax = Get-StatSummary ($clientTicks | ForEach-Object { [double]$_.client.decode_max_ms })
$cRenP50 = Get-StatSummary ($clientTicks | ForEach-Object { [double]$_.client.render_interval_p50_ms })
$cRenP95 = Get-StatSummary ($clientTicks | ForEach-Object { [double]$_.client.render_interval_p95_ms })
$cRenMax = Get-StatSummary ($clientTicks | ForEach-Object { [double]$_.client.render_interval_max_ms })
$cQMax = ($clientTicks | Measure-Object -Property { $_.client.decoder_queue_max } -Maximum).Maximum

$totalDrops = ($clientTicks | Measure-Object -Property { $_.client.dropped_frames } -Sum).Sum
$totalWaitIdr = ($clientTicks | Measure-Object -Property { $_.client.dropped_waiting_idr } -Sum).Sum
$totalOoo = ($clientTicks | Measure-Object -Property { $_.client.ooo_packets } -Sum).Sum
$totalIdrReqTv = ($clientTicks | Measure-Object -Property { $_.client.idr_requests } -Sum).Sum
$totalStut25 = ($clientTicks | Measure-Object -Property { $_.client.stutters_gt_25ms } -Sum).Sum
$totalStut40 = ($clientTicks | Measure-Object -Property { $_.client.stutters_gt_40ms } -Sum).Sum
$totalAudGaps = ($clientTicks | Measure-Object -Property { $_.client.audio_seq_gaps } -Sum).Sum
$totalAudUnderruns = ($clientTicks | Measure-Object -Property { $_.client.audio_underruns } -Sum).Sum

if ($clientTicks.Count -gt 0) {
    Write-Host ""
    Write-Host "[3] TV TCL ANDROID TV (RED + MEDIACODEC + SUAVIDAD)" -ForegroundColor Yellow
    Write-Host ("  FPS decodif.    : avg {0} | min {1} | p50 {2}" -f $cFps.Avg, $cFps.Min, $cFps.P50)
    Write-Host ("  RTT TCP (ms)    : p50={0} | p95={1} | max={2}" -f $cRtt.P50, $cRtt.P95, $cRtt.Max)
    Write-Host ("  Reensamblado(ms): p50={0} | p95={1}" -f $cReP50.P50, $cReP95.P95)
    Write-Host ("  Jitter RX (ms)  : p95={0}" -f $cJitP95.P95)
    Write-Host ("  Decode HW (ms)  : p50={0} | p95={1} | max={2} | cola max={3}" -f $cDecP50.P50, $cDecP95.P95, $cDecMax.Max, $cQMax)
    Write-Host ("  Render pace (ms): p50={0} | p95={1} | max={2}" -f $cRenP50.P50, $cRenP95.P95, $cRenMax.Max)
    Write-Host ("  Stutters        : >25ms={0} | >40ms={1}" -f $totalStut25, $totalStut40)
    Write-Host ("  Perdidas red    : dropped_frames={0} | wait_idr={1} | ooo_pkts={2} | idr_reqs={3}" -f $totalDrops, $totalWaitIdr, $totalOoo, $totalIdrReqTv)
    Write-Host ("  Audio           : seq_gaps={0} | AudioTrack underruns={1}" -f $totalAudGaps, $totalAudUnderruns)
}

if ($hostTicks.Count -gt 0 -and $clientTicks.Count -gt 0) {
    $oneWayNetMs = [Math]::Round($cRtt.P50 / 2.0, 2)
    $glassToGlassMs = [Math]::Round($hCapP50.P50 + $hEncP50.P50 + $hSendP50.P50 + $oneWayNetMs + $cReP50.P50 + $cDecP50.P50, 2)
    Write-Host ""
    Write-Host "[4] PRESUPUESTO DE LATENCIA ESTIMADO (GLASS-TO-GLASS p50)" -ForegroundColor Yellow
    Write-Host ("  Cap({0}) + Enc({1}) + Send({2}) + Net1Way({3}) + Reasm({4}) + Dec({5}) = ~{6} ms (+ panel TV)" -f `
        $hCapP50.P50, $hEncP50.P50, $hSendP50.P50, $oneWayNetMs, $cReP50.P50, $cDecP50.P50, $glassToGlassMs)
}

Write-Host ""
Write-Host "[5] DIAGNOSTICO Y TUNING RECOMENDADO" -ForegroundColor Green
$findings = 0

if ($hostTicks.Count -gt 0 -and ($reusedPct -gt 15.0 -or $maxDxgiAccum -ge 3)) {
    $findings++
    Write-Host ("  * Desfase de cadencia DXGI (reused={0}%, max AccumulatedFrames={1}):" -f $reusedPct, $maxDxgiAccum) -ForegroundColor White
    Write-Host "    -> El juego corre fuera de fase con 60 Hz (ej. 164 Hz). Prueba limitar el juego a 60/120 FPS o alinear captura a DXGI vsync." -ForegroundColor Gray
}

if ($clientTicks.Count -gt 0 -and ($totalDrops -gt 0 -or $totalOoo -gt 20 -or $cReP95.P95 -gt 8.0)) {
    $findings++
    Write-Host ("  * Perdida/reordenamiento Wi-Fi (dropped={0}, ooo={1}, reassembly p95={2}ms):" -f $totalDrops, $totalOoo, $cReP95.P95) -ForegroundColor White
    Write-Host "    -> Hay rafagas UDP saturando Wi-Fi. Ajusta micro-pacing en streamer.rs, baja bitrate a 12-15 Mbps o fija canal 5 GHz." -ForegroundColor Gray
}

if ($clientTicks.Count -gt 0 -and ($cRenP95.P95 -gt 21.0 -or $totalStut25 -gt 3) -and $totalDrops -eq 0 -and $cJitP95.P95 -lt 5.0) {
    $findings++
    Write-Host ("  * Judder de vsync en TV TCL sin perdida de red (render p95={0}ms, stutters>25ms={1}, jit p95={2}ms):" -f $cRenP95.P95, $totalStut25, $cJitP95.P95) -ForegroundColor White
    Write-Host "    -> Los frames llegan a tiempo pero se muestran fuera de fase con 60 Hz del panel. Agrega pacing con Choreographer / releaseOutputBuffer(idx, ptsNs)." -ForegroundColor Gray
}

if ($clientTicks.Count -gt 0 -and ($cDecP95.P95 -gt 12.0 -or $cQMax -gt 2)) {
    $findings++
    Write-Host ("  * Cola o latencia alta en MediaCodec de la TV (decode p95={0}ms, queue max={1}):" -f $cDecP95.P95, $cQMax) -ForegroundColor White
    Write-Host "    -> El decodificador hardware acumula frames; revisa perfil H.264 o activa drop-old-frame antes de encolar." -ForegroundColor Gray
}

if ($hostTicks.Count -gt 0 -and $hEncP95.P95 -gt 8.0) {
    $findings++
    Write-Host ("  * Contencion en NVENC / GPU (encode p95={0}ms):" -f $hEncP95.P95) -ForegroundColor White
    Write-Host "    -> El juego satura la GPU; reduce ligeramente la carga grafica o calidad en juego." -ForegroundColor Gray
}

if ($clientTicks.Count -gt 0 -and ($totalAudUnderruns -gt 0 -or $totalAudGaps -gt 5)) {
    $findings++
    Write-Host ("  * Cortes de audio (underruns={0}, seq_gaps={1}):" -f $totalAudUnderruns, $totalAudGaps) -ForegroundColor White
    Write-Host "    -> Sube ligeramente el buffer de AudioTrack (de ~20ms a ~30ms) o agrega jitter buffer de 1 paquete (5ms)." -ForegroundColor Gray
}

if ($findings -eq 0) {
    Write-Host "  * Sesion limpia: sin cuellos de botella criticos detectados en los datos capturados." -ForegroundColor Cyan
}
Write-Host ""
