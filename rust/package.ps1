# Local Windows preview package, not the WPF release channel.
#Requires -Version 7.0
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
    $output = Join-Path $PSScriptRoot '../artifacts/rust'
    $dir = Join-Path $graph.target_directory ("bundle-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force $dir, $output | Out-Null
    Copy-Item (Join-Path $graph.target_directory 'release/flickd-preview.exe') $dir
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
    $hash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
    "$hash  $name.zip" | Set-Content "$zip.sha256" -Encoding ascii
    Write-Output "$zip  $hash"
} finally {
    Pop-Location
}
