#Requires -Version 7.0
[CmdletBinding(DefaultParameterSetName = 'Stage')]
param(
    [Parameter(Mandatory)][System.Collections.IDictionary]$Metadata,
    [Parameter(Mandatory)][ValidateSet('x86_64-pc-windows-msvc')][string]$TargetTriple,
    [Parameter(Mandatory, ParameterSetName = 'Stage')][string]$StageDirectory,
    [Parameter(Mandatory, ParameterSetName = 'Audit')][switch]$AuditOnly
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$utf8 = [Text.UTF8Encoding]::new($false, $true)
# Narrow allowlist: never discover source, scripts, executables or test assets.
$noticeName = '^(?:(?:un)?licen[cs]e|copying|notices?|copyright|attribution|ofl|authors|credits|third[-_ ]party[-_ ]notices?)(?:[._ -]|$)'
$grantName = '^(?:(?:un)?licen[cs]e|copying|ofl)(?:[._ -]|$)'
$noticeExtension = '^(?:\.(?:txt|md|rst|text|[0-9]+(?:_[A-Za-z0-9_-]+)?)|)$'

function Get-NoticeHash([byte[]]$Bytes) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($sha.ComputeHash($Bytes)).Replace('-', '').ToLowerInvariant() }
    finally { $sha.Dispose() }
}

function Resolve-NoticeFile([string]$Root, [string]$Relative, [switch]$Explicit) {
    $parts = $Relative -split '[/\\]'
    foreach ($part in $parts) {
        if ($part -notmatch '^[A-Za-z0-9._ +()@-]+$' -or $part -match '[. ]$|^\.' -or
            $part -match '^(?:con|prn|aux|nul|com[0-9]|lpt[0-9])(?:\.|$)') {
            throw "Unsafe notice path: $Relative"
        }
    }
    $leaf = $parts[-1]
    if ((!$Explicit -and $leaf -notmatch $noticeName) -or [IO.Path]::GetExtension($leaf) -notmatch $noticeExtension) {
        throw "Not an allowlisted text notice: $Relative"
    }
    $cursor = $Root
    for ($i = 0; $i -lt $parts.Length; $i++) {
        $cursor = Join-Path $cursor $parts[$i]
        $entry = Get-Item -LiteralPath $cursor -Force -ErrorAction SilentlyContinue
        if ($null -eq $entry) { throw "Missing notice: $Relative" }
        if (($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            ($entry.PSIsContainer -ne ($i -lt ($parts.Length - 1)))) {
            throw "Unexpected notice file type/link: $Relative"
        }
    }
    if ($entry.Length -eq 0 -or $entry.Length -gt 256KB) { throw "Unexpected notice size: $Relative" }
    $entry.FullName
}

function New-NoticeRecord([string]$Path, [string]$Relative, [string]$Origin, [string]$Role) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $text = $utf8.GetString($bytes).TrimStart([char]0xfeff).Trim()
    if (!$text -or $text -match '[\x00-\x08\x0b\x0c\x0e-\x1f]' -or $text.StartsWith('#!')) {
        throw "Invalid notice text: $Relative"
    }
    if ($text -match '^(?:\.\.?[/\\])+[^\s]+$') { throw "Notice is a path placeholder: $Relative" }
    if ($Role -in 'license','declared-license-file','embedded-license' -and $text.Length -lt 100) {
        throw "Notice looks like a short label, not license text: $Relative"
    }
    $relativeZip = $Relative.Replace('\', '/')
    if (![IO.Path]::GetExtension($relativeZip).Equals('.txt', [StringComparison]::OrdinalIgnoreCase)) {
        $relativeZip += '.txt'
    }
    [pscustomobject]@{
        Path = $relativeZip; Origin = $Origin; Role = $Role
        SHA256 = Get-NoticeHash $bytes; Bytes = $bytes
    }
}

$packages = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
$nodes = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
if ($Metadata.version -ne 1 -or !$Metadata.resolve.root) { throw 'Expected Cargo metadata v1 with a resolved project root' }
foreach ($p in $Metadata.packages) { $packages.Add($p.id, $p) }
foreach ($node in $Metadata.resolve.nodes) { $nodes.Add($node.id, $node) }
$project = $packages[$Metadata.resolve.root]
if ($project.name -cne 'flickd-preview' -or $project.source) { throw 'Expected the FlickD project as the Cargo metadata root' }

# Cargo metadata is a conservative source graph (not a linker map). Traverse
# normal and build edges by full package ID, preserving build context downstream.
$contexts = [Collections.Generic.Dictionary[string,int]]::new([StringComparer]::Ordinal)
$pending = [Collections.Generic.Queue[object]]::new()
$pending.Enqueue(@{ Id = $project.id; Mode = 1 })
$buildEdges = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
$edgeKinds = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
while ($pending.Count) {
    $next = $pending.Dequeue()
    if (!$nodes.ContainsKey($next.Id) -or !$packages.ContainsKey($next.Id)) { throw "Unresolved package $($next.Id)" }
    $old = 0
    [void]$contexts.TryGetValue($next.Id, [ref]$old)
    if ($old -band $next.Mode) { continue }
    $contexts[$next.Id] = $old -bor $next.Mode
    foreach ($dep in $nodes[$next.Id].deps) {
        if (!$dep.dep_kinds.Count -or !$packages.ContainsKey($dep.pkg)) { throw "Incomplete dependency edge from $($next.Id)" }
        foreach ($kind in $dep.dep_kinds) {
            if ($kind.kind -ceq 'dev') { continue }
            if ($null -ne $kind.kind -and $kind.kind -cne 'build') { throw "Unknown Cargo dependency kind: $($kind.kind)" }
            if (!$edgeKinds.ContainsKey($dep.pkg)) { $edgeKinds.Add($dep.pkg, [Collections.Generic.HashSet[string]]::new()) }
            $mode = $next.Mode
            if ($kind.kind -ceq 'build') {
                [void]$edgeKinds[$dep.pkg].Add('build')
                [void]$buildEdges.Add("$($next.Id)`t$($dep.pkg)`t$($kind.target)")
                $mode = 2
            } else { [void]$edgeKinds[$dep.pkg].Add('normal') }
            if ('proc-macro' -cin @($packages[$dep.pkg].targets.kind)) { $mode = 2 }
            $pending.Enqueue(@{ Id = $dep.pkg; Mode = $mode })
        }
    }
}

$reviewRoot = Join-Path $PSScriptRoot 'notices'
$review = Get-Content -LiteralPath (Join-Path $reviewRoot 'Reviewed.json') -Raw -Encoding utf8 | ConvertFrom-Json -AsHashtable
if ($review.schema -ne 1) { throw 'Unexpected Reviewed.json schema' }
$rules = $review.packages
$reviewedNames = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
foreach ($ruleId in $rules.Keys) {
    if ($ruleId -cnotmatch '#(?<name>[A-Za-z0-9_-]+)@[^@]+$') { throw "Malformed reviewed package ID: $ruleId" }
    [void]$reviewedNames.Add($Matches.name)
}
$rows = [Collections.Generic.List[object]]::new()
$issues = [Collections.Generic.List[object]]::new()
$destinations = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
$ids = [string[]]@($contexts.Keys | Where-Object { $_ -cne $project.id })
[Array]::Sort($ids, [StringComparer]::Ordinal)
if (!$ids.Count) { throw 'Cargo metadata has no third-party dependency packages' }
foreach ($id in $ids) {
    $pkg = $packages[$id]
    if ($pkg.name -notmatch '^[A-Za-z0-9_-]+$' -or $pkg.version -notmatch '^[0-9][A-Za-z0-9.+-]*$') { throw "Invalid package identity: $id" }
    $root = Split-Path -LiteralPath $pkg.manifest_path
    $packageKey = "$($pkg.name)-$($pkg.version)-$((Get-NoticeHash ($utf8.GetBytes($id))).Substring(0,16))"
    $files = [Collections.Generic.List[object]]::new()
    $problems = [Collections.Generic.List[string]]::new()
    $rule = $rules[$id]
    if (!$rule -and $reviewedNames.Contains($pkg.name)) {
        $problems.Add('Previously reviewed package name has a new version or source; recheck the full license and embedded notices')
    }
    $candidates = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    $vcs = $null
    if ($rule -or (!$pkg.license_file -and !(Get-ChildItem -LiteralPath $root -File | Where-Object Name -match $grantName))) {
        $vcsInfo = Join-Path $root '.cargo_vcs_info.json'
        if (Test-Path -LiteralPath $vcsInfo -PathType Leaf) {
            $vcs = (Get-Content -LiteralPath $vcsInfo -Raw -Encoding utf8 | ConvertFrom-Json -AsHashtable)['git']['sha1']
        }
    }
    foreach ($f in (Get-ChildItem -LiteralPath $root -File -Force | Sort-Object Name)) {
        if ($f.Name -notmatch $noticeName -or $f.Extension -notmatch $noticeExtension) { continue }
        $role = if ($f.Name -match $grantName) { 'license' } else { 'attribution' }
        $candidates[$f.Name] = $role
    }
    if ($pkg.license_file) {
        # Cargo emits a crate-relative normalized path for packaged registry
        # crates. Do not follow files outside the resolved crate root.
        $candidates[[string]$pkg.license_file.Replace('\', '/')] = 'declared-license-file'
    }
    if ($rule) {
        if ($rule['revision'] -and $vcs -cne $rule['revision']) { throw "Notice review revision mismatch: $id" }
        if ($rule['license'] -and $pkg.license -cne $rule['license']) { throw "Notice review license declaration mismatch: $id" }
        foreach ($ignored in $rule['exclude']) { [void]$candidates.Remove($ignored) }
        foreach ($nested in $rule['nested']) { $candidates[$nested] = 'embedded-license' }
    }
    $localPaths = [string[]]@($candidates.Keys)
    [Array]::Sort($localPaths, [StringComparer]::Ordinal)
    foreach ($relative in $localPaths) {
        try {
            $p = Resolve-NoticeFile $root $relative -Explicit:($candidates[$relative] -ceq 'declared-license-file')
            $files.Add((New-NoticeRecord $p $relative "crate:$relative" $candidates[$relative]))
        } catch { $problems.Add($_.Exception.Message) }
    }
    if ($rule) {
        foreach ($source in $rule['originals']) {
            try {
                if ($source.path -cnotmatch '^upstream/[A-Za-z0-9][A-Za-z0-9_-]*/[A-Za-z0-9][A-Za-z0-9._+-]*/LICENSE[A-Za-z0-9._+-]*\.txt$' -or
                    $source.sha256 -cnotmatch '^[a-f0-9]{64}$' -or !$source.origin -or $source.role -cnotin 'license','embedded-license','attribution') {
                    throw 'Reviewed original must have a safe path, SHA-256, provenance and recognized role'
                }
                $p = Resolve-NoticeFile $reviewRoot $source.path
                $candidate = New-NoticeRecord $p $source.path $source.origin $source.role
                if ($source.sha256 -cne $candidate.SHA256) { throw "Reviewed original SHA-256 mismatch: $($source.path)" }
                $files.Add($candidate)
            } catch { $problems.Add($_.Exception.Message) }
        }
        foreach ($supplement in $rule['sameCommit']) {
            try {
                if (!$packages.ContainsKey($supplement.id)) { throw "Reviewed source package not present: $($supplement.id)" }
                $other = $packages[$supplement.id]
                if ($pkg.repository -cne $other.repository -or !$vcs) { throw 'Reviewed source repository/revision is not shared' }
                $otherRoot = Split-Path -LiteralPath $other.manifest_path
                $otherVcs = (Get-Content -LiteralPath (Join-Path $otherRoot '.cargo_vcs_info.json') -Raw -Encoding utf8 | ConvertFrom-Json -AsHashtable)['git']['sha1']
                if ($vcs -cne $otherVcs) { throw 'Reviewed source package revision mismatch' }
                foreach ($relative in $supplement.files) {
                    $p = Resolve-NoticeFile $otherRoot $relative
                    $files.Add((New-NoticeRecord $p $relative "same-commit:$($other.id):$relative@$vcs" 'license'))
                }
            } catch { $problems.Add($_.Exception.Message) }
        }
        foreach ($issue in $rule['open']) { $problems.Add($issue) }
    }
    if (!$pkg.license -and !$pkg.license_file) { $problems.Add('Cargo metadata has neither license nor license-file') }
    if (!($files | Where-Object Role -In 'license','declared-license-file')) {
        $problems.Add('No verified primary license text in the crate or reviewed sources')
    }
    foreach ($file in $files) {
        $file.Path = "licenses/$packageKey/$($file.Path)"
        if (!$destinations.Add($file.Path)) { $problems.Add("Duplicate Windows ZIP path: $($file.Path)") }
    }
    if ($problems.Count) {
        $issues.Add([pscustomobject]@{ Id = $id; Repository = $pkg.repository; Revision = $vcs; Reasons = $problems.ToArray() })
    }
    $scope = switch ($contexts[$id]) { 1 { 'target' } 2 { 'build/host' } 3 { 'target;build/host' } }
    $rows.Add([pscustomobject]@{
        Id = $id; License = $pkg.license; LicenseFile = $pkg.license_file; Source = $pkg.source
        Repository = $pkg.repository; Revision = $vcs; Context = $scope
        IncomingKinds = (@($edgeKinds[$id] | Sort-Object) -join ';'); Files = $files.ToArray()
    })
}

if ($AuditOnly) {
    foreach ($row in $rows) {
        $row.Files = @($row.Files | Select-Object Path, Origin, Role, SHA256)
    }
    return [pscustomobject]@{
        Target = $TargetTriple; PackageCount = $rows.Count; BuildEdgeCount = $buildEdges.Count
        NoticeCount = $destinations.Count; Packages = $rows.ToArray(); Issues = $issues.ToArray()
    }
}
if ($issues.Count) {
    $details = $issues | ForEach-Object { "$($_.Id): $($_.Reasons -join '; ')" }
    throw "Third-party notice audit blocked $($issues.Count) of $($rows.Count) packages. Check release-tools/notices and rerun with -AuditOnly.`n$($details -join "`n")"
}

$stage = Get-Item -LiteralPath $StageDirectory -Force
if (!$stage.PSIsContainer -or ($stage.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'StageDirectory must be an existing ordinary directory' }
foreach ($name in 'LICENSE','WINSHUN-NOTICE.txt') {
    $requiredFile = Get-Item -LiteralPath (Join-Path $stage.FullName $name) -Force
    if ($requiredFile.PSIsContainer -or $requiredFile.Length -eq 0 -or ($requiredFile.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected nonempty original $name in the stage"
    }
}
foreach ($name in 'licenses','THIRD-PARTY.txt') {
    if (Get-Item -LiteralPath (Join-Path $stage.FullName $name) -Force -ErrorAction SilentlyContinue) { throw "Stage already contains $name" }
}

function Join-NoticeTsv([object[]]$Values) {
    ($Values | ForEach-Object { ([string]$_).Replace("`t", '\t').Replace("`r", '\r').Replace("`n", '\n') }) -join "`t"
}

function Write-NewNotice([string]$Path, [byte[]]$Content) {
    $stream = [IO.File]::Open($Path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try { $stream.Write($Content, 0, $Content.Length) } finally { $stream.Dispose() }
}

$lines = [Collections.Generic.List[string]]::new()
$lines.Add('FlickD Windows x64 third-party source and notice inventory')
$lines.Add("Target: $TargetTriple; packages: $($rows.Count); build edges: $($buildEdges.Count); files: $($destinations.Count)")
$lines.Add('Input: cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc')
$lines.Add('Includes normal and build dependencies, and host proc macros; excludes dev-only edges. This conservative source inventory is not a binary linkage map or a legal compliance determination.')
$lines.Add('Declared license expressions are Cargo metadata, not a selection of license terms. Notice originals are stored byte-for-byte as text under licenses/.')
$lines.Add('See LICENSE for FlickD MIT, and WINSHUN-NOTICE.txt for the WinShun attribution and original MIT notice.')
$lines.Add('')
$lines.Add("package_id`tdeclared_license`tdeclared_license_file`tpackage_source`tupstream_repository`treviewed_vcs_revision`tcontext`tincoming_edge_kinds`trole`tfile`tsha256`torigin")
$null = New-Item -ItemType Directory -Path (Join-Path $stage.FullName 'licenses')
foreach ($row in $rows) {
    foreach ($file in $row.Files) {
        $destination = Join-Path $stage.FullName $file.Path
        $null = [IO.Directory]::CreateDirectory((Split-Path -LiteralPath $destination))
        Write-NewNotice $destination $file.Bytes
        $lines.Add((Join-NoticeTsv @($row.Id,$row.License,$row.LicenseFile,$row.Source,$row.Repository,$row.Revision,$row.Context,$row.IncomingKinds,$file.Role,$file.Path,$file.SHA256,$file.Origin)))
    }
}
Write-NewNotice (Join-Path $stage.FullName 'THIRD-PARTY.txt') ($utf8.GetBytes(($lines -join "`n") + "`n"))
