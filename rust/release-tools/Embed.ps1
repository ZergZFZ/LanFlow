# Raw byte format shared with build.rs, src/disclosure.rs and verify-release.py.
# No local filesystem paths are serialized. Archive records are ordinal-sorted.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Documents, [Parameter(Mandatory)][string]$Archive)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'Bundle.ps1')

$directory = (Get-Item -LiteralPath $Documents).FullName
$required = @('LICENSE', 'README.md', 'RELEASE-NOTES.md', 'WINSHUN-NOTICE.txt', 'THIRD-PARTY.txt')
$files = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::OrdinalIgnoreCase)
$total = 0L
foreach ($file in Get-ReleaseTreeFile $directory) {
    $name = [IO.Path]::GetRelativePath($directory, $file.FullName).Replace('\', '/')
    $isLicense = $name -cmatch '^licenses/[A-Za-z0-9_. +()@-]+-[0-9a-f]{16}/(?:[A-Za-z0-9_. +()@-]+/)*[A-Za-z0-9_. +()@-]+\.txt\z'
    if ($name.Length -gt 240 -or ($name -cnotin $required -and !$isLicense) -or
        @($name.Split('/') | Where-Object { $_.StartsWith('.') -or $_.EndsWith('.') -or $_.EndsWith(' ') -or
            $_.Split('.')[0].TrimEnd() -match '^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])$' }).Count) {
        throw "Unsafe disclosure entry name: $name"
    }
    if ($file.Length -le 0 -or $file.Length -gt 2MB) { throw "Invalid disclosure entry size: $name" }
    $total += $file.Length
    if ($total -gt 32MB -or $files.Count -eq 4096) { throw 'Release disclosures exceed the index limit.' }
    $files.Add($name, $file.FullName)
}
foreach ($name in $required) {
    if (!$files.ContainsKey($name)) { throw "Missing release disclosure: $name" }
}
if ($files.Count -le $required.Count) { throw 'No third-party license notices.' }

$paths = [Collections.Generic.List[string]]::new($files.Keys)
$paths.Sort([StringComparer]::Ordinal)
$utf8 = [Text.UTF8Encoding]::new($false, $true)
$stream = [IO.File]::Open($Archive, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
$writer = [IO.BinaryWriter]::new($stream)
try {
    $writer.Write([byte[]][Text.Encoding]::ASCII.GetBytes("FDRDOC1`0"))
    $writer.Write([uint32]$paths.Count)
    $total = 0L
    foreach ($name in $paths) {
        $raw = [IO.File]::ReadAllBytes($files[$name])
        $total += $raw.Length
        if (!$raw.Length -or $raw.Length -gt 2MB -or $total -gt 32MB) { throw "Invalid disclosure bytes: $name" }
        $text = $utf8.GetString($raw)
        if ($name -eq 'THIRD-PARTY.txt' -and $text -match '(?i)(?:(?<![A-Z0-9])[A-Z]:[\\/]|file://|\\\\[^\\\r\n\t]+\\)') {
            throw 'Third-party index contains a local/absolute path.'
        }
        $memory = [IO.MemoryStream]::new()
        try {
            $compress = [IO.Compression.DeflateStream]::new($memory, [IO.Compression.CompressionLevel]::Optimal, $true)
            try { $compress.Write($raw, 0, $raw.Length) } finally { $compress.Dispose() }
            $packed = $memory.ToArray()
        } finally { $memory.Dispose() }
        $pathBytes = [Text.Encoding]::ASCII.GetBytes($name)
        $writer.Write([uint16]$pathBytes.Length)
        $writer.Write([uint32]$raw.Length)
        $writer.Write([uint32]$packed.Length)
        $writer.Write([byte[]][Security.Cryptography.SHA256]::HashData($raw))
        $writer.Write([byte[]]$pathBytes)
        $writer.Write([byte[]]$packed)
        if ($stream.Position -gt 16MB) { throw 'Compressed disclosures exceed the resource limit.' }
    }
} finally { $writer.Dispose() }
