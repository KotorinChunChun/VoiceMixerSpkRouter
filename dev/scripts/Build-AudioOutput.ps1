#Requires -Version 7.0
param(
    [Parameter(Mandatory)][string]$Destination,
    [switch]$SkipBuild,
    [string]$CacheDirectory = (Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'target/audio-output-build')
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$project = Join-Path $PSScriptRoot 'output-backends-probe/OutputBackendsProbe.csproj'
$cache = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($CacheDirectory)
$source = Join-Path $cache 'portaudio'
$nativeBuild = Join-Path $cache 'portaudio-build'
$published = Join-Path $cache 'publish'
$portCommit = '147dd722548358763a8b649b3e4b41dfffbcfbb6'
$naudioCommit = '4f8889e2bd34c3978a25652c6c172fa1502ccba3'

if (-not $SkipBuild) {
    [void][IO.Directory]::CreateDirectory($cache)
    if (-not (Test-Path -LiteralPath (Join-Path $source '.git'))) {
        & git clone --depth 1 --branch v19.7.0 https://github.com/PortAudio/portaudio.git $source | Out-Host
        if ($LASTEXITCODE) { throw 'PortAudioの公式ソースを取得できません。' }
    }
    $head = & git -C $source rev-parse HEAD
    if ($LASTEXITCODE -or $head -ne $portCommit -or (& git -C $source status --porcelain)) {
        throw 'PortAudioのソースが固定コミットと一致しません。'
    }
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    $cmake = if (Test-Path -LiteralPath $vswhere) {
        & $vswhere -latest -products '*' -find 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe' |
            Select-Object -First 1
    }
    if (-not $cmake) {
        $cmake = (Get-Command cmake -CommandType Application -ErrorAction Stop).Source
    }
    & $cmake -S $source -B $nativeBuild -A x64 -DPA_BUILD_STATIC=OFF -DPA_BUILD_SHARED=ON -DPA_DLL_LINK_WITH_STATIC_RUNTIME=ON -DPA_USE_ASIO=OFF -DPA_USE_WDMKS=ON | Out-Host
    if ($LASTEXITCODE) { throw 'PortAudioの構成に失敗しました。' }
    & $cmake --build $nativeBuild --config Release | Out-Host
    if ($LASTEXITCODE) { throw 'PortAudioのビルドに失敗しました。' }
    $runtimeMetadata = Invoke-RestMethod 'https://builds.dotnet.microsoft.com/dotnet/release-metadata/10.0/releases.json' -TimeoutSec 30
    $runtimeVersion = [version]$runtimeMetadata.'latest-runtime'
    if ($runtimeVersion.Major -ne 10 -or $runtimeVersion.Minor -ne 0) { throw '同梱する.NET 10の版を確認できません。' }
    & dotnet publish $project -c Release --self-contained true "-p:RuntimeFrameworkVersion=$runtimeVersion" -p:RestoreLockedMode=true -p:DebugType=none -p:DebugSymbols=false --artifacts-path (Join-Path $cache 'dotnet') -o $published | Out-Host
    if ($LASTEXITCODE) { throw '追加の音声出力をビルドできません。' }

    Copy-Item -LiteralPath (Join-Path $nativeBuild 'Release/portaudio_x64.dll') -Destination $published -Force
    Copy-Item -LiteralPath (Join-Path $source 'LICENSE.txt') -Destination (Join-Path $published 'LICENSE-PortAudio.txt') -Force
    $naudioLicense = Join-Path $published 'LICENSE-NAudio.txt'
    if (-not (Test-Path -LiteralPath $naudioLicense)) {
        Invoke-WebRequest "https://raw.githubusercontent.com/naudio/NAudio/$naudioCommit/LICENSE" -TimeoutSec 30 -OutFile $naudioLicense
    }
    $packageRoot = if ($env:NUGET_PACKAGES) { $env:NUGET_PACKAGES } else { Join-Path $env:USERPROFILE '.nuget/packages' }
    foreach ($name in @('LICENSE', 'THIRD-PARTY-NOTICES')) {
        Copy-Item -LiteralPath (Join-Path $packageRoot "system.numerics.tensors/9.0.0/$name.TXT") -Destination (Join-Path $published "$name-System.Numerics.Tensors.txt") -Force
        Copy-Item -LiteralPath (Join-Path $packageRoot "microsoft.netcore.app.runtime.win-x64/$runtimeVersion/$name.TXT") -Destination (Join-Path $published "$name-dotnet.txt") -Force
    }
}
foreach ($name in @('OutputBackendsProbe.exe', 'portaudio_x64.dll', 'coreclr.dll', 'LICENSE-NAudio.txt', 'LICENSE-PortAudio.txt')) {
    if (-not (Test-Path -LiteralPath (Join-Path $published $name) -PathType Leaf)) {
        throw "追加音声出力の成果物がありません: $name"
    }
}
[void][IO.Directory]::CreateDirectory($Destination)
Get-ChildItem -LiteralPath $published -Force | Copy-Item -Destination $Destination -Recurse -Force
