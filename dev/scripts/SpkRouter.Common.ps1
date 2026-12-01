#Requires -Version 7.0
# Start/Install共通。SpkRouterのCargo操作だけを扱い、配備・設定・起動は行わない。
function Invoke-SpkRouterCargo {
    param(
        [Parameter(Mandatory)]
        [string]$ProjectRoot,
        [Parameter(Mandatory)]
        [ValidateSet('TargetDirectory', 'DebugBuild', 'ReleaseBuild')]
        [string]$Operation
    )

    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw 'cargoが見つかりません。Rustをインストールしてください。'
    }
    $backendRoot = $ProjectRoot
    $manifest = Join-Path $backendRoot 'Cargo.toml'
    # backend側の.cargo設定も含め、metadataとbuildを同じ作業フォルダーで実行する。
    Push-Location -LiteralPath $backendRoot
    try {
        if ($Operation -eq 'TargetDirectory') {
            $metadataJson = & cargo metadata --manifest-path $manifest --format-version 1 --no-deps
            if ($LASTEXITCODE -ne 0) {
                throw "Cargoの出力先取得に失敗しました。終了コード: $LASTEXITCODE"
            }
            $metadata = ($metadataJson -join [Environment]::NewLine) | ConvertFrom-Json
            return [string]$metadata.target_directory
        }

        $buildArguments = @('build', '--manifest-path', $manifest)
        $configurationName = 'デバッグ'
        if ($Operation -eq 'ReleaseBuild') {
            $buildArguments += '--release'
            $configurationName = 'リリース'
        }
        $buildArguments += @('--bin', 'voicemixer-spk')
        # Cargoの標準出力を関数の戻り値へ混ぜない。ビルドログは画面へ流す。
        & cargo @buildArguments | Out-Host
        if ($LASTEXITCODE -ne 0) {
            throw "VoiceMixerSpkRouterの${configurationName}ビルドに失敗しました。終了コード: $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}

# Windowsのファイル版では初回版の第4成分も0として格納される。
function Get-SpkRouterFileVersion {
    param([Parameter(Mandatory)][System.Diagnostics.FileVersionInfo]$Info)

    $version = [version]::new($Info.FileMajorPart, $Info.FileMinorPart, $Info.FileBuildPart, $Info.FilePrivatePart)
    if ($version.Revision -eq 0) { return $version.ToString(3) }
    return $version.ToString(4)
}

function Read-SpkRouterDefinition {
    param([Parameter(Mandatory)][string]$ProjectRoot)

    $definition = Get-Content -LiteralPath (Join-Path $ProjectRoot 'tool.json') -Raw | ConvertFrom-Json
    $version = $definition.version
    [version]$parsed = $null
    if ($version -isnot [string] -or
        $version -cnotmatch '\A(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(\.[1-9][0-9]*)?\z' -or
        -not [version]::TryParse($version, [ref]$parsed) -or
        ($parsed.Major, $parsed.Minor, $parsed.Build, $parsed.Revision | Where-Object { $_ -gt 65535 })) {
        throw '製品定義の版番号が不正です。'
    }
    return $definition
}
