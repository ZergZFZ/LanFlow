# Local Windows preview package, not the WPF release channel.
#Requires -Version 7.0
param([ValidatePattern('^[a-zA-Z0-9][a-zA-Z0-9-]{0,31}$')][string]$Suffix)
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    $triple = 'x86_64-pc-windows-msvc'
    if ((rustc -vV) -notcontains "host: $triple") { throw "Requires $triple" }
    cargo build --release --locked --bin flickd-preview
    if ($LASTEXITCODE) { throw 'Release build failed' }
    $graph = cargo metadata --locked --format-version 1 --filter-platform $triple | ConvertFrom-Json -AsHashtable
    if ($LASTEXITCODE) { throw 'Cargo metadata failed' }
    $app = $graph.packages | Where-Object name -eq 'flickd-preview'
    $name = "FlickD-$($app.version)-win-x64-preview"
    if ($Suffix) { $name += "-$Suffix" }
    $output = Join-Path $PSScriptRoot '../artifacts/rust'
    $dir = Join-Path $graph.target_directory ("bundle-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force $dir, $output | Out-Null
    $exeName = 'flickd-preview.exe'
    $builtExe = Join-Path $graph.target_directory "release/$exeName"
    Copy-Item $builtExe $dir
    Copy-Item '../LICENSE', './README.md' $dir
    Copy-Item './WINSHUN-NOTICE.txt' $dir

    # Bundle upstream license/notice files as data, not executable scripts.
    $notices = Join-Path $dir 'licenses'
    $inventory = foreach ($pkg in $graph.packages | Where-Object source | Sort-Object name,version) {
        $key = "$($pkg.name)-$($pkg.version)"
        $files = Get-ChildItem -LiteralPath (Split-Path $pkg.manifest_path) -File |
            Where-Object Name -Match '^(LICEN[SC]E|COPYING|NOTICE|UNLICEN[SC]E)'
        foreach ($file in $files) {
            $to = Join-Path $notices $key
            New-Item -ItemType Directory -Force $to | Out-Null
            $copy = Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $to "$($file.Name).txt") -PassThru
            if ($copy.LastWriteTime.Year -lt 1980) { $copy.LastWriteTime = [datetime]'1980-01-02' }
        }
        "$key`t$($pkg.license)`thttps://crates.io/crates/$($pkg.name)/$($pkg.version)"
    }
    $inventory | Set-Content (Join-Path $dir 'THIRD-PARTY.txt') -Encoding utf8
    $zip = Join-Path $output "$name.zip"
    Compress-Archive -Path "$dir/*" -DestinationPath $zip -Force

    # Verify the packed executable without extracting or running it. Keep the
    # existing ZIP checksum format and publish a separate extracted-EXE checksum.
    $expectedExeHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $builtExe).Hash.ToLowerInvariant()
    $archive = [System.IO.Compression.ZipFile]::OpenRead($zip)
    try {
        foreach ($required in @($exeName, 'LICENSE', 'README.md', 'WINSHUN-NOTICE.txt', 'THIRD-PARTY.txt')) {
            if (@($archive.Entries.Where({ $_.FullName -ceq $required })).Count -ne 1) {
                throw "Expected exactly one $required at the ZIP root"
            }
        }
        $exeStream = $archive.GetEntry($exeName).Open()
        try {
            $exeHash = (Get-FileHash -Algorithm SHA256 -InputStream $exeStream).Hash.ToLowerInvariant()
        } finally {
            $exeStream.Dispose()
        }
        if ($exeHash -ne $expectedExeHash) { throw 'Bundled EXE checksum differs from the release build' }
    } finally {
        $archive.Dispose()
    }
    $hash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
    "$hash  $name.zip" | Set-Content "$zip.sha256" -Encoding ascii
    "$exeHash  $exeName" | Set-Content "$zip.exe.sha256" -Encoding ascii
    Write-Warning 'Do not launch the build-tree EXE as a distribution check. Verify the release source and hashes, then follow the README for normal Windows Explorer extraction and launch if policy allows. This script does not change permissions or determine the launched process integrity.' -WarningAction Continue
    Write-Output "$zip  $hash"
} finally {
    Pop-Location
}
