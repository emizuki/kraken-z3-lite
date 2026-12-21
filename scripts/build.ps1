param([switch]$Usb)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $root 'Cargo.toml'
$exe = $null
$features = @()
$name = 'KrakenLite'
$output = Join-Path $root 'dist\preview'
if ($Usb) {
    $features = @('--features', 'experimental-lcd')
    $name = 'KrakenLite-USB'
    $output = Join-Path $root 'dist\usb'
}
cargo build --release --locked --no-default-features @features --manifest-path $manifest --bin KrakenLite --message-format json-render-diagnostics | ForEach-Object {
    $event = $_ | ConvertFrom-Json
    if ($event.reason -eq 'compiler-artifact' -and $event.target.name -eq 'KrakenLite') {
        $exe = $event.executable
    }
}
if ($LASTEXITCODE) { exit $LASTEXITCODE }
if (!$exe) { throw 'Missing KrakenLite executable in Cargo output' }

New-Item -ItemType Directory -Path $output -Force | Out-Null
$binary = Join-Path $output "$name.exe"
$archive = Join-Path $output "$name-portable.zip"
Copy-Item -LiteralPath $exe -Destination $binary -Force
Compress-Archive -LiteralPath $binary -DestinationPath $archive -CompressionLevel Optimal -Force
Write-Output "Executable: $binary"
Write-Output "Portable:   $archive"
