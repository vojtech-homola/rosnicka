# The signing key is supplied only to the protected release job.
# Run this script with pwsh. The installer itself also supports Windows PowerShell.
#requires -Version 7.3
param([Parameter(Mandatory)][string]$Version, [switch]$DryRun)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/..").Path
$dist = Join-Path $root 'target/dist'
$archive = "rosnicka-$Version-windows-x64.zip"
$work = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path $work | Out-Null
try {
    $key = Join-Path $work 'release'
    if ($DryRun) {
        # Disposable signatures and damaged test files must never end up in dist.
        Copy-Item -LiteralPath (Join-Path $dist $archive) -Destination $work
        $dist = $work
        ssh-keygen.exe -q -t ed25519 -N '' -f $key
        if ($LASTEXITCODE -ne 0) { throw 'Could not generate test key.' }
    } else {
        if (!$env:ROSNICKA_RELEASE_KEY) { throw 'Missing release signing key.' }
        [IO.File]::WriteAllText($key, $env:ROSNICKA_RELEASE_KEY.Replace("`r`n", "`n").Trim() + "`n", [Text.Encoding]::ASCII)
        Remove-Item Env:ROSNICKA_RELEASE_KEY
    }
    # Keep only the runner's identity on the private key ACL.
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    icacls.exe $key /inheritance:r /grant:r "${identity}:(F)" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Failed to protect the release key.' }
    $zip = Join-Path $dist $archive
    $manifest = Join-Path $dist 'SHA256SUMS'
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText($manifest, "$hash  $archive`n", [Text.Encoding]::ASCII)
    ssh-keygen.exe -Y sign -f $key -n rosnicka-release $manifest
    if ($LASTEXITCODE -ne 0) { throw 'Signing failed.' }
    Move-Item "$manifest.sig" "$manifest.ssh" -Force
    $installer = Join-Path $root 'install.ps1'
    if ($DryRun) {
        $trusted = ((Get-Content "$root/assets/release.pub" -Raw).Trim() -split ' ')[1]
        $test = ((Get-Content "$key.pub" -Raw).Trim() -split ' ')[1]
        $original = Get-Content $installer -Raw
        $script = $original.Replace($trusted, $test)
        if ($script -ceq $original) { throw 'Installer is missing the expected release key.' }
        $installer = Join-Path $work 'test.ps1'
        [IO.File]::WriteAllText($installer, $script)
    }
    & $installer -CheckDirectory $dist -Version $Version
    if ($DryRun) {
        powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $installer -CheckDirectory $dist -Version $Version
        if ($LASTEXITCODE -ne 0) { throw 'Windows PowerShell installer check failed.' }

        function Test-Rejection([string] $expected) {
            try {
                & $installer -CheckDirectory $dist -Version $Version
            } catch {
                if ($_.Exception.Message -cne $expected) { throw }
                Write-Host "Rejected as expected ($expected)"
                return
            }
            throw "Expected rejection ($expected)"
        }
        $signed = [IO.File]::ReadAllBytes($manifest)
        [IO.File]::AppendAllText($manifest, "changed`n")
        Test-Rejection 'Release signature verification failed.'
        [IO.File]::WriteAllBytes($manifest, $signed)
        [IO.File]::AppendAllText($zip, 'changed')
        Test-Rejection "Checksum mismatch for $archive."
    }
} finally {
    Remove-Item -LiteralPath $work -Force -Recurse
}
