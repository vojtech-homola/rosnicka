$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

cargo build --locked --release --bin rosnicka
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$version = ($metadata.packages | Where-Object name -eq 'rosnicka').version
$targetDirectory = $metadata.target_directory

$dist = Join-Path $targetDirectory 'dist'
New-Item -ItemType Directory -Force -Path $dist | Out-Null
$archive = Join-Path $dist "rosnicka-$version-windows-x64.zip"

Compress-Archive -Force -DestinationPath $archive -LiteralPath @(
    (Join-Path $targetDirectory 'release/rosnicka.exe'),
    'scripts/rosnickaupdate.cmd',
    'LICENSE'
)
Write-Host "Created $archive"
