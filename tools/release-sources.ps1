# Generate source assets from the requested revision, never from uncommitted files.
param([Parameter(Mandatory)][string]$Revision)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = Split-Path $PSScriptRoot
. "$root/native/common.ps1"
$commit = git -C $root rev-parse --verify --end-of-options "$Revision^{commit}"
if ($LASTEXITCODE -or !$commit) { throw "Unknown revision: $Revision" }
$files = git -C $root ls-tree -r --name-only $commit
$dest = Join-Path $root "dist/sources/$commit"
$cache = Join-Path $root '.build/compliance'
New-Item -ItemType Directory -Force $dest | Out-Null
$ffmpeg = git -C $root show "${commit}:native/build-ffmpeg.ps1" | Out-String
if ($ffmpeg -cnotmatch "(?m)^\`$Version = '([0-9.]+)'" ) { throw 'Check FFmpeg version' }
$version = $Matches[1]
if ($ffmpeg -cnotmatch "(?m)^\`$Sha256 = '([A-Fa-f0-9]{64})'") { throw 'Check FFmpeg hash' }
$hash = $Matches[1]
$ff = "ffmpeg-$version.tar.xz"
Get-Pinned "https://ffmpeg.org/releases/$ff" "$cache/$ff" $hash
Copy-Item "$cache/$ff" $dest -Force
$names = @($ff)
if ($files -contains 'native/build-openal.ps1') {
    $script = git -C $root show "${commit}:native/build-openal.ps1" | Out-String
    if (!$script.Contains("`$version = '1.25.2'")) { throw 'Review the updated OpenAL Soft source and checksum.' }
    $al = 'openal-soft-1.25.2.tar.gz'
    Get-Pinned 'https://github.com/kcat/openal-soft/archive/refs/tags/1.25.2.tar.gz' "$cache/$al" 'FB27E5839AA11F0E5B9D33756965291FAD5D6909AB928EA1F796F4A1A6877894'
    Copy-Item "$cache/$al" $dest -Force
    $names += $al
}
$archive = "super-airpods-source-$commit.zip"
git -C $root archive --format=zip --prefix="super-airpods-$commit/" --output="$dest/$archive" $commit
if ($LASTEXITCODE) { throw 'Source archive creation failed' }
$names += $archive
$names | ForEach-Object { "$((Get-FileHash "$dest/$_").Hash.ToLowerInvariant())  $_" } |
    Set-Content "$dest/SOURCE-SHA256SUMS.txt" -Encoding ascii
$date = git -C $root show -s --format=%cs $commit
@"
### 对应源码 / Corresponding source

Liu223344 与贡献者基于 Yurcek 的 wair-pods（上游为 fpndev 的 WPods）修改。此版本源码日期为 $date。
Modified by Liu223344 and contributors from Yurcek's wair-pods and fpndev's WPods. Source revision dated $date.
[GPL-3.0-only source and build scripts](https://github.com/Liu223344/super-airpods/tree/$commit).
本页附件提供应用及音频库源码。Download the following sources from this release and check SOURCE-SHA256SUMS.txt.

$(($names | ForEach-Object { "- $_" }) -join [Environment]::NewLine)
"@ | Set-Content "$dest/SOURCE-INFO.md" -Encoding utf8
foreach ($item in ($names + @("SOURCE-SHA256SUMS.txt","SOURCE-INFO.md"))) { Join-Path $dest $item }
