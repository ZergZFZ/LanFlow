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
        'rust/README.md', 'rust/WINSHUN-NOTICE.txt', 'rust/release-tools/Bundle.ps1', 'rust/release-tools/Notices.ps1'
    )
    $optional = @('rust/preview.rc', 'rust/release.rc', 'rust/app.manifest', 'rust/RELEASE-NOTES.md')
    $files = [Collections.Generic.List[string]]::new()
    foreach ($relative in $required + $optional) {
        $path = Join-Path $Root $relative
        if (!$required.Contains($relative) -and !(Test-Path -LiteralPath $path)) { continue }
        $file = Get-Item -LiteralPath $path -Force
        Assert-ReleaseRegularItem $file
        if ($file.PSIsContainer) { throw "Expected a file: $path" }
        for ($parent = $file.Directory; $parent -and $parent.FullName -ne $Root; $parent = $parent.Parent) {
            Assert-ReleaseRegularItem $parent
        }
        $files.Add($relative)
    }
    if (!$files.Contains('rust/preview.rc') -and !$files.Contains('rust/release.rc')) {
        throw 'A release resource script is required.'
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
            if ($relative -ceq 'rust/release-tools/notices/Reviewed.json' -or
                $relative -cmatch '^rust/release-tools/notices/upstream/[A-Za-z0-9_.+-]+/[A-Za-z0-9_.+-]+/LICENSE[A-Za-z0-9_.+-]*\.txt$') {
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
    if ($vi.ProductVersion -cne $Version -or $fileVersion -cne '3.0.0.0' -or
        $vi.FileVersion -cne '3.0.0.0' -or $vi.OriginalFilename -cne 'FlickD.exe') {
        throw "PE identity mismatch: ProductVersion='$($vi.ProductVersion)', FileVersion='$fileVersion'/'$($vi.FileVersion)', OriginalFilename='$($vi.OriginalFilename)'"
    }
}

function New-VerifiedReleaseZip([string]$Payload, [string]$ZipPath, [string[]]$RequiredFiles) {
    $sources = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($file in Get-ReleaseTreeFile $Payload) {
        $entry = [IO.Path]::GetRelativePath($Payload, $file.FullName).Replace('\', '/')
        if ($entry -cnotin $RequiredFiles -and
            $entry -cnotmatch '^licenses/[A-Za-z0-9_.+-]+-[a-f0-9]{16}/(?:[A-Za-z0-9_.+-]+/)*[A-Za-z0-9_.+-]+\.txt$') {
            throw "Unexpected release payload: $entry"
        }
        if ($entry.Split('/') -contains '..' -or $entry.Split('/') -contains '.') { throw "Unsafe ZIP entry: $entry" }
        if ($file.Length -eq 0) { throw "Empty release payload: $entry" }
        $sources.Add($entry, (Get-ReleaseHash $file.FullName))
    }
    foreach ($entry in $RequiredFiles) {
        if (!$sources.ContainsKey($entry)) { throw "Missing release payload: $entry" }
    }
    if ($sources.Count -eq $RequiredFiles.Count) { throw 'No dependency license files were staged.' }

    $archive = [IO.Compression.ZipFile]::Open($ZipPath, [IO.Compression.ZipArchiveMode]::Create)
    try {
        $entries = [Collections.Generic.List[string]]::new($sources.Keys)
        $entries.Sort([StringComparer]::Ordinal)
        foreach ($entry in $entries) {
            $file = $archive.CreateEntry($entry, [IO.Compression.CompressionLevel]::Optimal)
            $file.LastWriteTime = [DateTimeOffset]::new(1980, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
            $in = [IO.File]::OpenRead((Join-Path $Payload $entry))
            try {
                $out = $file.Open()
                try { $in.CopyTo($out) } finally { $out.Dispose() }
            } finally { $in.Dispose() }
        }
    } finally { $archive.Dispose() }

    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $archive = [IO.Compression.ZipFile]::OpenRead($ZipPath)
    try {
        foreach ($entry in $archive.Entries) {
            $name = $entry.FullName
            if (!$seen.Add($name) -or !$sources.ContainsKey($name)) { throw "Duplicate or unexpected ZIP entry: $name" }
            $stream = $entry.Open()
            try { $hash = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash.ToLowerInvariant() }
            finally { $stream.Dispose() }
            if ($hash -cne $sources[$name]) { throw "Corrupted ZIP entry: $name" }
        }
    } finally { $archive.Dispose() }
    if ($seen.Count -ne $sources.Count) { throw 'ZIP payload is incomplete.' }
    $sources['FlickD.exe']
}

function Move-VerifiedReleaseDirectory([string]$Stage, [string]$Destination) {
    if (Test-Path -LiteralPath $Destination) { throw "Release destination already exists: $Destination" }
    # All callers stage under the same parent volume. Directory.Move cannot replace an existing destination.
    [IO.Directory]::Move($Stage, $Destination)
}
