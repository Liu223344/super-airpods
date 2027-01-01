# Use OpenAL Soft's Win64 binary and embedded HRTF via a private import library.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
. "$PSScriptRoot\common.ps1"

$version = '1.25.2'
$package = "openal-soft-$version-bin"
$root = [IO.Path]::GetFullPath("$PSScriptRoot\..\.build\native")
$archive = "$root\src\dl\$package.zip"
$obj = "$root\obj\openal"
$bin = "$root\bin"
$sdk = "$obj\$package"
Get-Pinned "https://github.com/kcat/openal-soft/releases/download/$version/$package.zip" $archive '67A0C4B800BD860C93C04F38CAF8CBE4875F9C84700AC430EFC451F70E265434'
# Use Equalizer APO 1.4's own LMMS VeSTige header for the host ABI.
$apo = '53d885f7f1a097b457e17a5206b7d60f647877a8'
Get-Pinned "https://raw.githubusercontent.com/mirror/equalizerapo/$apo/helpers/aeffectx.h" "$root\src\dl\aeffectx.h" '3296A5264F60B51C7A712C6C5A9F3B05BFF39250A941CA0AD44BDB06A2483C23'
New-Item -ItemType Directory -Force $obj, $bin | Out-Null
& "$env:SystemRoot\System32\tar.exe" -xf $archive -C $obj "$package/include" "$package/libs/Win64/OpenAL32.def" "$package/bin/Win64/soft_oal.dll" "$package/COPYING" "$package/LICENSE-pffft"
if ($LASTEXITCODE) { throw 'OpenAL Soft extraction failed' }

Import-Msvc
# Bind to the bundled implementation by name, bypassing the system OpenAL router.
lib /nologo /machine:x64 /name:soft_oal.dll "/def:$sdk\libs\Win64\OpenAL32.def" "/out:$obj\soft_oal.lib"
if ($LASTEXITCODE) { throw 'OpenAL import library failed' }
cl /nologo /LD /O2 /MT /EHsc /std:c++20 /guard:cf /Brepro "/I$sdk\include" "/Fo$obj\openal.obj" "$PSScriptRoot\openal.cc" "$obj\soft_oal.lib" /link /guard:cf "/out:$obj\wair_openal.dll" "/implib:$obj\wair_openal.lib"
if ($LASTEXITCODE) { throw 'OpenAL adapter build failed' }
cl /nologo /LD /O2 /MT /EHsc /std:c++20 /guard:cf /Brepro "/I$root\src\dl" "/Fo$obj\spatial_vst.obj" "$PSScriptRoot\spatial_vst.cc" advapi32.lib ole32.lib /link /guard:cf "/out:$obj\wair_spatial_vst.dll" "/implib:$obj\wair_spatial_vst.lib"
if ($LASTEXITCODE) { throw 'Equalizer APO plugin build failed' }
Copy-Item "$sdk\bin\Win64\soft_oal.dll", "$obj\wair_openal.dll", "$obj\wair_spatial_vst.dll" $bin -Force
Copy-Item "$sdk\COPYING" "$bin\OpenAL-COPYING.txt" -Force
Copy-Item "$sdk\LICENSE-pffft" "$bin\OpenAL-LICENSE-pffft.txt" -Force
