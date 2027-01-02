function Assert-ReleaseRegularItem($Item) {
    if ($Item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Release input/path must not be a reparse point: $($Item.FullName)"
    }
}

function Get-ReleaseTreeFile([string]$Root) {
    $dir = Get-Item -LiteralPath $Root -Force
    Assert-ReleaseRegularItem $dir
    if (!$dir.PSIsContainer) { throw "Expected a directory: $Root" }
    foreach ($item in Get-ChildItem -LiteralPath $Root -Force) {
        Assert-ReleaseRegularItem $item
        if ($item.PSIsContainer) { Get-ReleaseTreeFile $item.FullName }
        else { $item }
    }
}

function Get-ReleaseHash([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Get-ReleaseSourceManifest([string]$Root) {
    $required = @(
        'LICENSE', 'native/FlickD.Desktop/Assets/FlickD.ico', 'native/FlickD.Desktop/Assets/FlickD.png',
        'rust/Cargo.toml', 'rust/Cargo.lock', 'rust/build.rs', 'rust/package-release.ps1', 'rust/verify-release.py',
        'rust/README.md', 'rust/RELEASE-NOTES.md', 'rust/WINSHUN-NOTICE.txt', 'rust/preview.rc',
        'rust/release-tools/Bundle.ps1', 'rust/release-tools/Notices.ps1', 'rust/release-tools/Embed.ps1',
        'rust/release-tools/notices/Reviewed.json'
    )
    $files = [Collections.Generic.List[string]]::new()
    foreach ($relative in $required) {
        $path = Join-Path $Root $relative
        $file = Get-Item -LiteralPath $path -Force
        Assert-ReleaseRegularItem $file
        if ($file.PSIsContainer) { throw "Expected a file: $path" }
        for ($parent = $file.Directory; $parent -and $parent.FullName -ne $Root; $parent = $parent.Parent) {
            Assert-ReleaseRegularItem $parent
        }
        $files.Add($relative)
    }
    foreach ($relative in @('rust/src', 'rust/tests', 'rust/examples')) {
        Assert-ReleaseRegularItem (Get-Item -LiteralPath (Join-Path $Root 'rust') -Force)
        foreach ($file in Get-ReleaseTreeFile (Join-Path $Root $relative)) {
            if ($file.Extension -ceq '.rs') { $files.Add([IO.Path]::GetRelativePath($Root, $file.FullName).Replace('\', '/')) }
        }
    }
    $reviewedNotices = Join-Path $Root 'rust/release-tools/notices'
    if (Test-Path -LiteralPath $reviewedNotices) {
        foreach ($file in Get-ReleaseTreeFile $reviewedNotices) {
            $relative = [IO.Path]::GetRelativePath($Root, $file.FullName).Replace('\', '/')
            if ($relative -cmatch '^rust/release-tools/notices/upstream/[A-Za-z0-9_.+-]+/[A-Za-z0-9_.+-]+/LICENSE[A-Za-z0-9_.+-]*\.txt$') {
                $files.Add($relative)
            }
        }
    }
    $files.Sort([StringComparer]::Ordinal)
    foreach ($relative in $files) {
        $path = Join-Path $Root $relative
        [ordered]@{ path = $relative; sha256 = Get-ReleaseHash $path }
    }
}

function Assert-ReleaseSourceManifest([string]$Root, [string]$Expected, [switch]$Exact) {
    $actual = @(Get-ReleaseSourceManifest $Root)
    if ((ConvertTo-Json -InputObject $actual -Compress) -cne $Expected) {
        throw "Release build inputs changed: $Root"
    }
    if ($Exact -and @(Get-ReleaseTreeFile $Root).Count -ne $actual.Count) {
        throw "Unexpected files in frozen release input: $Root"
    }
}

function Assert-ReleasePe([string]$Path, [string]$Version) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Missing DOS/PE signature.' }
        $reader.BaseStream.Position = 0x3c
        $pe = $reader.ReadUInt32()
        $reader.BaseStream.Position = $pe
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'Expected an x64 PE executable.'
        }
        $reader.BaseStream.Position = $pe + 20
        if ($reader.ReadUInt16() -lt 70) { throw 'PE optional header is incomplete.' }
        $null = $reader.ReadUInt16() # COFF characteristics.
        if ($reader.ReadUInt16() -ne 0x20b) { throw 'Expected PE32+.' }
        $reader.BaseStream.Position = $pe + 24 + 68
        if ($reader.ReadUInt16() -ne 2) { throw 'Expected Windows GUI subsystem.' }
    } finally { $reader.Dispose() }
    $vi = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    $fileVersion = "$($vi.FileMajorPart).$($vi.FileMinorPart).$($vi.FileBuildPart).$($vi.FilePrivatePart)"
    $expected = ($Version -split '-', 2)[0] + '.0'
    if ($vi.ProductVersion -cne $Version -or $fileVersion -cne $expected -or
        $vi.FileVersion -cne $expected -or $vi.OriginalFilename -cne 'FlickD.exe' -or $vi.FileDescription -cne 'FlickD') {
        throw "PE identity mismatch: ProductVersion='$($vi.ProductVersion)', FileVersion='$fileVersion'/'$($vi.FileVersion)', OriginalFilename='$($vi.OriginalFilename)'"
    }
}

function Move-VerifiedReleaseDirectory([string]$Stage, [string]$Destination) {
    if (Test-Path -LiteralPath $Destination) { throw "Release destination already exists: $Destination" }
    # All callers stage under the same parent volume. Directory.Move cannot replace an existing destination.
    [IO.Directory]::Move($Stage, $Destination)
}
