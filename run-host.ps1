param(
    [int]$Width = 1920,
    [int]$Height = 1080,
    [int]$Fps = 60,
    [int]$BitrateKbps = 15000,
    [int]$Monitor = 0,
    [ValidateSet("xbox", "ds4")]
    [string]$Gamepad = "xbox",
    [switch]$Telemetry
)

$exe = Join-Path $PSScriptRoot "host-windows\target\release\screener-host.exe"
if (-not (Test-Path $exe)) {
    Write-Host "Compilando Screener Host en modo release..." -ForegroundColor Cyan
    cargo build --release --manifest-path (Join-Path $PSScriptRoot "host-windows\Cargo.toml")
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
}

$extraArgs = @("--gamepad", $Gamepad)
if ($Telemetry) {
    $extraArgs += "--telemetry"
}

Write-Host "Iniciando Screener Host (${Width}x${Height} @ ${Fps} FPS, ${BitrateKbps} kbps, gamepad=$Gamepad, telemetry=$($Telemetry.IsPresent))..." -ForegroundColor Green
& $exe --width $Width --height $Height --fps $Fps --bitrate-kbps $BitrateKbps --monitor $Monitor @extraArgs
