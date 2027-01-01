# FlickD Rust local Windows x64 distribution. Not a WPF release or an upload.
# Use -ReuseTargetCache only when no other build is using rust/target.
#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^3\.0\.0(?:-(?:beta|rc)\.[1-9][0-9]*)?\z')][string]$Version,
    [string]$CargoPath,
    [string]$RustcPath,
    [switch]$ReuseTargetCache
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
if (!$IsWindows) { throw 'This script packages Windows only.' }
. (Join-Path $PSScriptRoot 'release-tools/Bundle.ps1')

function Get-SourceHead([string]$Path) {
    $sha = & git --no-optional-locks -C $Path rev-parse HEAD
    if ($LASTEXITCODE -or $sha -cnotmatch '^[0-9a-f]{40,64}$') { throw 'Cannot determine source worktree HEAD.' }
    $sha
}

function Set-ReleaseProcessEnvironment([string]$Name, $Value) {
    # PowerShell binds a bare $null as an empty string for this .NET API.
    # Keep an absent value distinct from an intentionally empty inherited value.
    if ($null -eq $Value) {
        [Environment]::SetEnvironmentVariable($Name, [NullString]::Value, 'Process')
    } else {
        [Environment]::SetEnvironmentVariable($Name, $Value, 'Process')
    }
}

$triple = 'x86_64-pc-windows-msvc'
$root = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
$output = Join-Path $root 'artifacts/rust'
$destination = Join-Path $output $Version
if (Test-Path -LiteralPath $destination) { throw "Release destination already exists: $destination" }
foreach ($directory in @($root, (Join-Path $root 'artifacts'), $output)) {
    Assert-ReleaseRegularItem ([IO.Directory]::CreateDirectory($directory))
}

# Accept an explicit installed compiler pair without requiring Rustup. For the
# usual Rustup shims resolve the paths using its local `which` command first.
if ([bool]$CargoPath -ne [bool]$RustcPath) { throw 'Pass -CargoPath and -RustcPath together.' }
Push-Location $PSScriptRoot
try {
    if (!$CargoPath) {
        $CargoPath = (Get-Command cargo.exe -CommandType Application).Source
        $RustcPath = (Get-Command rustc.exe -CommandType Application).Source
    }
    foreach ($program in @('CargoPath', 'RustcPath')) {
        $value = [IO.Path]::GetFullPath((Get-Variable $program -ValueOnly), $PSScriptRoot)
        $rustup = Join-Path (Split-Path $value) 'rustup.exe'
        if (Test-Path -LiteralPath $rustup -PathType Leaf) {
            $value = & $rustup which ([IO.Path]::GetFileNameWithoutExtension($value))
            if ($LASTEXITCODE -or !$value) { throw 'Rustup toolchain is not installed; no installation was attempted.' }
        }
        Set-Variable $program (Get-Item -LiteralPath $value -ErrorAction Stop).FullName
    }
} finally { Pop-Location }
$gitHead = Get-SourceHead $root

$rustInfo = @(& $RustcPath -vV)
if ($LASTEXITCODE -or $rustInfo -cnotcontains "host: $triple") { throw "Requires installed Rust host $triple." }
$cargoInfo = @(& $CargoPath -Vv)
if ($LASTEXITCODE) { throw 'Cannot determine Cargo version.' }

$inputs = @(Get-ReleaseSourceManifest $root)
$expectedInputs = ConvertTo-Json -InputObject $inputs -Compress
$temp = Join-Path $output ('.staging-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temp | Out-Null
$stage = Join-Path $temp 'publish'
$evidence = Join-Path $stage 'evidence'
$snapshot = Join-Path $evidence 'source'
$snapshotRust = Join-Path $snapshot 'rust'
$payload = Join-Path $temp 'payload'
$targetDir = if ($ReuseTargetCache) { Join-Path $PSScriptRoot 'target' } else { Join-Path $temp 'target' }
$previous = @{}
$environment = @{
    CARGO_NET_OFFLINE = 'true'; CARGO_TARGET_DIR = $targetDir; RUSTC = $RustcPath;
    CARGO_BUILD_TARGET = $null; RUSTC_WRAPPER = $null; RUSTC_WORKSPACE_WRAPPER = $null
}
try {
    foreach ($dir in @($payload, $snapshot, $targetDir)) {
        Assert-ReleaseRegularItem ([IO.Directory]::CreateDirectory($dir))
    }
    foreach ($inputFile in $inputs) {
        $to = Join-Path $snapshot $inputFile.path
        [IO.Directory]::CreateDirectory((Split-Path $to)) | Out-Null
        [IO.File]::Copy((Join-Path $root $inputFile.path), $to, $false)
    }
    $manifest = Join-Path $evidence 'source-inputs.json'
    ConvertTo-Json -InputObject $inputs | Set-Content -LiteralPath $manifest -Encoding utf8
    Assert-ReleaseSourceManifest $snapshot $expectedInputs -Exact
    Assert-ReleaseSourceManifest $root $expectedInputs
    if ((Get-SourceHead $root) -cne $gitHead) { throw 'Source worktree HEAD changed while freezing inputs.' }

    foreach ($key in $environment.Keys) {
        $previous[$key] = [Environment]::GetEnvironmentVariable($key, 'Process')
        Set-ReleaseProcessEnvironment $key $environment[$key]
    }
    $buildArgs = @('build', '--locked', '--offline', '--release', '--bin', 'flickd-preview', '--message-format=json-render-diagnostics')
    if (!$ReuseTargetCache) { $buildArgs += @('--target', $triple) }
    $metadataArgs = @('metadata', '--locked', '--offline', '--format-version', '1', '--filter-platform', $triple)
    $builtExe = [IO.Path]::GetFullPath((Join-Path $targetDir $(if ($ReuseTargetCache) {
        'release/flickd-preview.exe'
    } else { "$triple/release/flickd-preview.exe" })))
    $encoding = [Console]::OutputEncoding
    Push-Location $snapshotRust
    try {
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        $metadataJson = @(& $CargoPath @metadataArgs)
        if ($LASTEXITCODE) { throw 'Locked offline Cargo metadata failed.' }
        $metadata = ($metadataJson -join "`n") | ConvertFrom-Json -AsHashtable
        $app = @($metadata.packages | Where-Object { $_.id -ceq $metadata.resolve.root })
        if ($app.Count -ne 1 -or $app[0].name -cne 'flickd-preview' -or $app[0].version -cne $Version) {
            throw "Requested version '$Version' does not match the frozen Cargo package."
        }
        if ([IO.Path]::GetFullPath($metadata.target_directory) -ne $targetDir) { throw 'Cargo resolved an unexpected target directory.' }
        $log = Join-Path $evidence 'cargo-build.log'
        $artifacts = [Collections.Generic.List[string]]::new()
        & $CargoPath @buildArgs 2>&1 | ForEach-Object {
            $line = [string]$_
            if (!$line.StartsWith('{')) { $line; return }
            $message = $line | ConvertFrom-Json -AsHashtable
            if ($message.reason -ceq 'compiler-artifact' -and $message.package_id -ceq $app[0].id -and
                $message.target.name -ceq 'flickd-preview' -and $message.executable) {
                $artifacts.Add([IO.Path]::GetFullPath($message.executable))
                "Cargo reported executable: $($message.executable)"
            } elseif ($message.reason -ceq 'compiler-message' -and $message.message.rendered) { $message.message.rendered }
        } | Tee-Object -LiteralPath $log | Write-Host
        if ($LASTEXITCODE) { throw 'Locked offline Cargo build failed.' }
        if ($artifacts.Count -ne 1 -or $artifacts[0] -ne $builtExe) { throw 'Cargo did not report the expected release executable.' }
    } finally {
        [Console]::OutputEncoding = $encoding
        Pop-Location
    }

    Assert-ReleaseSourceManifest $snapshot $expectedInputs -Exact
    $exe = Join-Path $payload 'FlickD.exe'
    $builtHash = Get-ReleaseHash $builtExe
    [IO.File]::Copy($builtExe, $exe, $false)
    Assert-ReleasePe $exe $Version
    $required = @('FlickD.exe', 'LICENSE', 'README.md', 'WINSHUN-NOTICE.txt', 'THIRD-PARTY.txt')
    [IO.File]::Copy((Join-Path $snapshot 'LICENSE'), (Join-Path $payload 'LICENSE'), $false)
    foreach ($file in @('README.md', 'WINSHUN-NOTICE.txt', 'RELEASE-NOTES.md')) {
        $inputPath = Join-Path $snapshotRust $file
        if (Test-Path -LiteralPath $inputPath -PathType Leaf) {
            [IO.File]::Copy($inputPath, (Join-Path $payload $file), $false)
            if ($file -eq 'RELEASE-NOTES.md') { $required += $file }
        }
    }
    & (Join-Path $snapshotRust 'release-tools/Notices.ps1') -Metadata $metadata -StageDirectory $payload -TargetTriple $triple

    $zipName = "FlickD-Rust-$Version-win-x64.zip"
    $zip = Join-Path $stage $zipName
    $exeHash = New-VerifiedReleaseZip $payload $zip $required
    if ($exeHash -cne $builtHash -or $builtHash -cne (Get-ReleaseHash $builtExe)) { throw 'Built and archived EXE hashes differ.' }
    $zipHash = Get-ReleaseHash $zip
    $manifestHash = Get-ReleaseHash $manifest
    [IO.File]::WriteAllText("$zip.sha256", "$zipHash  $zipName`n", [Text.Encoding]::ASCII)
    [IO.File]::WriteAllText("$zip.exe.sha256", "$exeHash  FlickD.exe`n", [Text.Encoding]::ASCII)
    [ordered]@{
        schemaVersion = 1; version = $Version; target = $triple; gitHead = $gitHead;
        sourceKind = 'working-tree-snapshot'; sourceManifestSha256 = $manifestHash;
        zipSha256 = $zipHash; exeSha256 = $exeHash; rustc = $rustInfo; cargo = $cargoInfo;
        metadataArgs = $metadataArgs; buildArgs = $buildArgs; buildExitCode = 0;
        reusedTargetCache = [bool]$ReuseTargetCache; powerShell = $PSVersionTable.PSVersion.ToString();
        windowsVersion = [Environment]::OSVersion.Version.ToString();
        windowsSdkVersion = $env:WindowsSDKVersion; vcToolsVersion = $env:VCToolsVersion;
        packagedUtc = [DateTimeOffset]::UtcNow.ToString('o')
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $evidence 'build.json') -Encoding utf8

    Assert-ReleaseSourceManifest $snapshot $expectedInputs -Exact
    Assert-ReleaseSourceManifest $root $expectedInputs
    if ((Get-SourceHead $root) -cne $gitHead) { throw 'Source worktree HEAD changed during packaging.' }
    if ((Get-ReleaseHash $manifest) -cne $manifestHash -or (Get-ReleaseHash $zip) -cne $zipHash) {
        throw 'Release ZIP or input manifest changed after verification.'
    }
    Move-VerifiedReleaseDirectory $stage $destination
    Write-Output (Join-Path $destination $zipName)
} finally {
    foreach ($key in $previous.Keys) { Set-ReleaseProcessEnvironment $key $previous[$key] }
    # The only recursive cleanup is the exact private directory created above.
    if ([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($temp)) -ceq $output -and
        [IO.Path]::GetFileName($temp) -cmatch '^\.staging-[0-9a-f]{32}$' -and (Test-Path -LiteralPath $temp)) {
        Remove-Item -LiteralPath $temp -Recurse -Force
    }
}
