param(
    [Parameter(Mandatory = $true)]
    [string]$TvIp,
    [int]$Port = 5555
)

$adb = "$env:LOCALAPPDATA\Android\Sdk\platform-tools\adb.exe"
$apk = Join-Path $PSScriptRoot "client-android-tv\app\build\outputs\apk\debug\app-debug.apk"

if (-not (Test-Path $adb)) {
    Write-Error "No se encontró adb.exe en $adb"
    exit 1
}

if (-not (Test-Path $apk)) {
    Write-Error "No se encontró el APK en $apk"
    exit 1
}

Write-Host "Conectando por Wi-Fi a tu TV TCL en ${TvIp}:${Port}..." -ForegroundColor Cyan
& $adb connect "${TvIp}:${Port}"
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

Write-Host "Si aparece un aviso de autorización en la pantalla de tu TV, acéptalo ahora." -ForegroundColor Yellow
Write-Host "Instalando Screener TV ($apk)..." -ForegroundColor Green
& $adb -s "${TvIp}:${Port}" install -r $apk
if ($LASTEXITCODE -eq 0) {
    Write-Host "¡Listo! Ya puedes abrir 'Screener TV' en tu TV TCL." -ForegroundColor Green
}
