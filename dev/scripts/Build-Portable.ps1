#Requires -Version 7.0
param([switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'SpkRouter.Common.ps1')
$projectRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Push-Location -LiteralPath $projectRoot
try {
    $definition = Read-SpkRouterDefinition -ProjectRoot $projectRoot
    $version = $definition.version
    $target = 'x86_64-pc-windows-msvc'
    $buildRoot = Join-Path $projectRoot 'target/portable'
    $executable = Join-Path $buildRoot "$target/release/voicemixer-spk.exe"
    if (-not $SkipBuild) {
        # 外部CRTを要求しない配布専用ビルド。通常のDebug/Releaseと分離する。
        $savedFlags = [Environment]::GetEnvironmentVariable('RUSTFLAGS','Process')
        $savedEncoded = [Environment]::GetEnvironmentVariable('CARGO_ENCODED_RUSTFLAGS','Process')
        $savedTarget = [Environment]::GetEnvironmentVariable('CARGO_TARGET_DIR','Process')
        try {
            $env:RUSTFLAGS = '-C target-feature=+crt-static'
            # 空のENCODED_RUSTFLAGSでも通常のRUSTFLAGSより優先されるため、同じ指定を明示する。
            $env:CARGO_ENCODED_RUSTFLAGS = "-C$([char]31)target-feature=+crt-static"
            $env:CARGO_TARGET_DIR = $buildRoot
            & cargo build --locked --release --target $target --bin voicemixer-spk | Out-Host
            if ($LASTEXITCODE -ne 0) { throw '配布EXEのビルドに失敗しました。' }
        } finally {
            [Environment]::SetEnvironmentVariable('RUSTFLAGS',$savedFlags,'Process')
            [Environment]::SetEnvironmentVariable('CARGO_ENCODED_RUSTFLAGS',$savedEncoded,'Process')
            [Environment]::SetEnvironmentVariable('CARGO_TARGET_DIR',$savedTarget,'Process')
        }
        & npm --prefix browser-extension ci | Out-Host
        if ($LASTEXITCODE -ne 0) { throw '拡張の依存導入に失敗しました。' }
        & npm --prefix browser-extension run build | Out-Host
        if ($LASTEXITCODE -ne 0) { throw '拡張のビルドに失敗しました。' }
    }
    $audioOutput = Join-Path $buildRoot 'audio-output'
    if (-not $SkipBuild) {
        & (Join-Path $PSScriptRoot 'Build-AudioOutput.ps1') -Destination $audioOutput
    }
    $extension = Join-Path $projectRoot 'browser-extension/dist'
    foreach ($required in @($executable,(Join-Path $extension 'manifest.json'),(Join-Path $audioOutput 'OutputBackendsProbe.exe'),(Join-Path $audioOutput 'portaudio_x64.dll'))) {
        if (-not (Test-Path -LiteralPath $required -PathType Leaf)) { throw "成果物がありません: $required" }
    }
    $exeVersion = (Get-Item -LiteralPath $executable).VersionInfo
    if ($exeVersion.ProductName -cne $definition.name -or
        $exeVersion.ProductVersion -cne $version -or
        (Get-SpkRouterFileVersion $exeVersion) -cne $version) {
        throw '配布EXEの製品名・版が製品定義と異なります。'
    }
    $output = Join-Path $projectRoot 'release/Publish'
    $stage = Join-Path $output ('staging/' + [guid]::NewGuid().ToString('N'))
    $package = Join-Path $stage 'VoiceMixerSpkRouter'
    [void][IO.Directory]::CreateDirectory($package)
    Copy-Item -LiteralPath $executable -Destination (Join-Path $package 'voicemixer-spk.exe')
    Copy-Item -LiteralPath $audioOutput -Destination (Join-Path $package 'audio-output') -Recurse
    Copy-Item -LiteralPath (Join-Path $projectRoot 'vendor/flacenc-0.5.1/LICENSE') -Destination (Join-Path $package 'LICENSE-flacenc.txt')
    Copy-Item -LiteralPath (Join-Path $projectRoot 'docs/portable-start.html') -Destination (Join-Path $package 'はじめに.html')
    Copy-Item -LiteralPath (Join-Path $projectRoot 'docs/spk-browser-capture.html') -Destination (Join-Path $package 'browser-capture.html')
    $extensionTarget = Join-Path $package 'browser-extension'
    [void][IO.Directory]::CreateDirectory($extensionTarget)
    Get-ChildItem -LiteralPath $extension -Force | Copy-Item -Destination $extensionTarget -Recurse -Force
    $commit = (& git rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'ソースのコミットを確認できません。' }
    [IO.File]::WriteAllText((Join-Path $package 'VERSION.txt'),"VoiceMixerSpkRouter v$version`nWindows x64 / static CRT`nSource: $commit`n")
    [IO.File]::WriteAllText((Join-Path $package 'README.txt'),"ZIPをすべて展開し、voicemixer-spk.exeをダブルクリックしてください。`r`n詳しい手順は はじめに.html を開いてください。`r`nRust・Node.js・PowerShell 7は不要です。`r`n")
    $files = @(Get-ChildItem -LiteralPath $package -File -Recurse)
    foreach ($file in $files) {
        $relative = [IO.Path]::GetRelativePath($package,$file.FullName).Replace('\','/')
        if ($relative -match '(?i)(spk-settings|spk-status|spk-router-project)\.json|\.(key|pem|pdb|log)$|(^|/)(private|temp|node_modules)/') { throw "設定または不要物が混入しました: $relative" }
    }
    $hashes = foreach ($file in $files | Sort-Object FullName) {
        $relative = [IO.Path]::GetRelativePath($package,$file.FullName).Replace('\','/')
        (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant() + '  ' + $relative
    }
    [IO.File]::WriteAllLines((Join-Path $package 'SHA256SUMS.txt'),[string[]]$hashes)
    & (Join-Path $PSScriptRoot 'test-public-payload-security.ps1') -Payload $package -ReportDirectory (Join-Path $projectRoot ("dev/history/v$version/logs/payload-security-"+[guid]::NewGuid().ToString('N'))) | Out-Host
    $zip = Join-Path $output "VoiceMixerSpkRouter-v$version-windows-x64.zip"
    Compress-Archive -LiteralPath $package -DestinationPath $zip -CompressionLevel Optimal -Force
    $zipHash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText(($zip+'.sha256'),($zipHash+'  '+[IO.Path]::GetFileName($zip)+"`n"))
    [pscustomobject]@{Version=$version;Zip=$zip;SHA256=$zipHash;Package=$package;Files=$files.Count+1;SourceCommit=$commit}
} finally { Pop-Location }
