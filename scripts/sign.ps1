# The signing key is supplied only to the protected release job.
param([Parameter(Mandatory)][string]$Version, [switch]$DryRun)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/..").Path
$dist = "$root/target/dist"
$archive = "rosnicka-$Version-windows-x64.zip"
$hash = (Get-FileHash -LiteralPath "$dist/$archive" -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText("$dist/SHA256SUMS", "$hash  $archive`n", [Text.Encoding]::ASCII)
$work = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path $work | Out-Null
try {
    $key = "$work/release"
    if ($DryRun) {
        ssh-keygen.exe -q -t ed25519 -N '' -f $key
        if ($LASTEXITCODE -ne 0) { throw 'Could not generate test key.' }
    } else {
        if (!$env:ROSNICKA_RELEASE_KEY) { throw 'Missing release signing key.' }
        [IO.File]::WriteAllText($key, $env:ROSNICKA_RELEASE_KEY.Trim() + "`n", [Text.Encoding]::ASCII)
        Remove-Item Env:ROSNICKA_RELEASE_KEY
    }
    # Keep only the runner's identity on the private key ACL.
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    icacls.exe $key /inheritance:r /grant:r "${identity}:(F)" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Failed to protect the release key.' }
    ssh-keygen.exe -Y sign -f $key -n rosnicka-release "$dist/SHA256SUMS"
    if ($LASTEXITCODE -ne 0) { throw 'Signing failed.' }
    Move-Item "$dist/SHA256SUMS.sig" "$dist/SHA256SUMS.ssh" -Force
    $installer = "$root/install.ps1"
    if ($DryRun) {
        $trusted = ((Get-Content "$root/assets/release.pub" -Raw).Trim() -split ' ')[1]
        $test = ((Get-Content "$key.pub" -Raw).Trim() -split ' ')[1]
        $script = (Get-Content $installer -Raw).Replace($trusted,$test)
        $installer = "$work/test.ps1"
        [IO.File]::WriteAllText($installer, $script)
    }
    & $installer -CheckDirectory $dist -Version $Version
} finally {
    Remove-Item -LiteralPath $work -Force -Recurse
}
