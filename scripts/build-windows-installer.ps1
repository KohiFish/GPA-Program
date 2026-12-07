param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RootDir

if (-not $SkipBuild) {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

$IsccCmd = Get-Command iscc -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source
if (-not $IsccCmd) {
    $SearchRoots = @(
        "${env:ProgramFiles(x86)}",
        "${env:ProgramFiles}",
        "${env:LocalAppData}\Programs"
    )
    $IsccCmd = $SearchRoots |
        Where-Object { $_ -and (Test-Path $_) } |
        ForEach-Object { Get-ChildItem -Path $_ -Directory -Filter "Inno Setup*" -ErrorAction SilentlyContinue } |
        Sort-Object Name -Descending |
        ForEach-Object { Join-Path $_.FullName "ISCC.exe" } |
        Where-Object { Test-Path $_ } |
        Select-Object -First 1
}

if (-not $IsccCmd) {
    Write-Error "Inno Setup (ISCC.exe) not found. Install it with: winget install JRSoftware.InnoSetup"
    exit 1
}

New-Item -ItemType Directory -Force -Path (Join-Path $RootDir "dist") | Out-Null
& $IsccCmd (Join-Path $PSScriptRoot "installer.iss")
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "Built: $RootDir\dist\Grade-Menu-Setup-x86_64.exe"
