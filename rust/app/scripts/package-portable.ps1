[CmdletBinding()]
param(
    [ValidateSet('never')]
    [string] $Publish = 'never',

    [string] $OutputDirectory,

    [string] $ExecutablePath
)

$ErrorActionPreference = 'Stop'
if (!$IsWindows -and $env:OS -ne 'Windows_NT') {
    throw 'The Windows package must be built on Windows.'
}

$crate = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$repository = (Resolve-Path -LiteralPath (Join-Path $crate '../..')).Path
$manifest = Get-Content -Raw -LiteralPath (Join-Path $crate 'Cargo.toml')
$package = [regex]::Match($manifest, '(?m)^version\s*=\s*"(?<version>\d+\.\d+\.\d+)"')
if (!$package.Success) {
    throw 'Cargo.toml must specify a stable version for the portable file.'
}
$version = $package.Groups['version'].Value
$target = 'x86_64-pc-windows-msvc'

if (!$ExecutablePath) {
    Push-Location -LiteralPath $crate
    try {
        cargo build --locked --release --target $target
        if ($LASTEXITCODE -ne 0) { throw 'The Windows release build failed.' }
        $targetDirectory = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
        $ExecutablePath = (Resolve-Path -LiteralPath (Join-Path $targetDirectory "$target/release/backspace-native.exe")).Path
    } finally {
        Pop-Location
    }
} else {
    $ExecutablePath = (Resolve-Path -LiteralPath $ExecutablePath).Path
}

$revision = git -C $repository rev-parse HEAD
if ($LASTEXITCODE -ne 0) { throw 'Could not identify the source revision.' }
$workingTree = git -C $repository status --porcelain
if ($LASTEXITCODE -ne 0) { throw 'Could not check the source tree.' }
if (!$OutputDirectory) {
    $stamp = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffZ')
    $OutputDirectory = Join-Path $crate "dist/$version-$stamp"
}
$destination = New-Item -ItemType Directory -Force -Path $OutputDirectory
$portableName = "Backspace-Native-$version-portable-x64.exe"
$archiveName = "Backspace-Native-$version-full-x64.zip"
$portable = Join-Path $destination.FullName $portableName
$archive = Join-Path $destination.FullName $archiveName
$checksums = Join-Path $destination.FullName 'SHA256SUMS.txt'
foreach ($file in @($portable, $archive, $checksums)) {
    if (Test-Path -LiteralPath $file) {
        throw "The artifact already exists: $file"
    }
}

# Check the PE architecture before copying an existing or newly built binary.
$binary = [System.IO.BinaryReader]::new([System.IO.File]::OpenRead($ExecutablePath))
try {
    if ($binary.ReadUInt16() -ne 0x5a4d -or $binary.BaseStream.Length -lt 64) {
        throw 'The input is not a Windows EXE.'
    }
    $binary.BaseStream.Position = 60
    $peOffset = $binary.ReadUInt32()
    if ($peOffset -lt 64 -or $peOffset + 26 -gt $binary.BaseStream.Length) {
        throw 'The EXE has an invalid PE header.'
    }
    $binary.BaseStream.Position = $peOffset
    if ($binary.ReadUInt32() -ne 0x4550 -or $binary.ReadUInt16() -ne 0x8664) {
        throw 'The input must be a Windows x64 EXE.'
    }
    $binary.BaseStream.Position = $peOffset + 24
    if ($binary.ReadUInt16() -ne 0x20b) {
        throw 'The input must be a 64-bit PE executable.'
    }
} finally {
    $binary.Dispose()
}

[System.IO.File]::Copy($ExecutablePath, $portable)
$portableHash = (Get-FileHash -LiteralPath $portable -Algorithm SHA256).Hash.ToLowerInvariant()
$sourceHash = (Get-FileHash -LiteralPath $ExecutablePath -Algorithm SHA256).Hash.ToLowerInvariant()
if ($portableHash -ne $sourceHash) {
    throw 'The portable file differs from the built binary.'
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$files = [ordered]@{
    $portableName = $portable
    'README.md' = (Join-Path $crate 'README.md')
    'LICENSE' = (Join-Path $repository 'LICENSE')
    'licenses/Inter-OFL.txt' = (Join-Path $crate 'assets/Inter-OFL.txt')
    'licenses/emoji-mart.LICENSE' = (Join-Path $crate 'assets/emoji-mart.LICENSE')
    'licenses/LiveKit.LICENSE' = (Join-Path $repository 'rust/vendor/livekit/LICENSE')
    'licenses/LiveKit.NOTICE' = (Join-Path $repository 'rust/vendor/livekit/NOTICE')
}
$zip = [System.IO.Compression.ZipFile]::Open($archive, [System.IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($entry in $files.GetEnumerator()) {
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
            $zip, $entry.Value, $entry.Key, [System.IO.Compression.CompressionLevel]::Optimal
        ) | Out-Null
    }
} finally {
    $zip.Dispose()
}

$verification = [System.IO.Compression.ZipFile]::OpenRead($archive)
try {
    $embedded = $verification.GetEntry($portableName).Open()
    try {
        $embeddedHash = (Get-FileHash -InputStream $embedded -Algorithm SHA256).Hash.ToLowerInvariant()
    } finally {
        $embedded.Dispose()
    }
    if ($embeddedHash -ne $portableHash) {
        throw 'The ZIP contains a different executable.'
    }
} finally {
    $verification.Dispose()
}

$archiveHash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
[System.IO.File]::WriteAllLines($checksums, @(
    "$portableHash  $portableName"
    "$archiveHash  $archiveName"
))
[pscustomobject]@{
    Version = $version
    Revision = $revision
    WorktreeModified = [bool]$workingTree
    Portable = $portable
    PortableSha256 = $portableHash
    Archive = $archive
    ArchiveSha256 = $archiveHash
    Checksums = $checksums
}
