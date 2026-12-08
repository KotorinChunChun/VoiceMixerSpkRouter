# Windows出力方式の比較試作

通常版の設定や常駐を使わず、同じ合成PCMで出力方式を比較する。試作は専用コマンドに分離し、通常版のインストーラーには含めない。既存の製品版番号は据え置く。

## 実装と検証

- [x] ASIOドライバーを列挙し、指定されたドライバーと左右チャンネルで合成PCMを出力する。既定では現在のサンプルレートを使い、バッファーはドライバー推奨値に任せる。このPCでは登録が0件だったため、未登録ドライバーと左右同一指定の拒否を検証した。ASIO実出力と実測遅延は未検証。
- [x] WASAPI共有・低遅延共有・排他を実装した。低遅延共有は条件を満たせない場合に通常共有へ自動移行せず、失敗をJSONで返す。VB-CABLEで各方式が24,000フレームを処理し、低遅延共有では実際に低遅延モードが有効と表示された。
- [x] 公式ソースからビルドしたPortAudioのWDM-KSで、機器一覧と明示した出力先への合成PCM出力を確認した。VB-CABLEで44.1 kHzの22,050フレームを処理した。DLL未指定も検出した。
- [x] 仮想ケーブルは既存のWindows出力として使用した。受け側の録音やOBSの取り込みは試験していない。
- [x] 通常版の設定・インストール・配布と、既存の別ブランチに手を加えずに試験した。

試験は専用のプロセスで、既定の無音PCMを使った。出力側の初期化とPCM処理を確認したもので、聴感、端から端までの遅延、実デバイスの長時間連続運転は未確認。

## CLIの使い方

プロジェクトのルートでPowerShell 7を使う。

```powershell
$logs = Join-Path $PWD 'dev/history/v1.0.17/logs/output-backends'
dotnet build dev/scripts/output-backends-probe/OutputBackendsProbe.csproj -p:RestoreLockedMode=true --artifacts-path (Join-Path $logs 'build')
$probe = Join-Path $logs 'build/bin/OutputBackendsProbe/debug/OutputBackendsProbe.exe'
& $probe list
```

`list` はWindowsの再生先IDとASIOドライバー名をJSONで返す。機器を試すときは必ずIDを指定する。既定では0.5秒分の無音を供給する。`--tone` を明示したときだけ、低い音量で左・右の順に確認音を出す。排他やWDM-KSは使用中の機器を占有する場合があるため、空いている試験用の出力を選ぶ。

```powershell
& $probe probe wasapi '<Windowsの再生先ID>'
& $probe probe wasapi-low '<Windowsの再生先ID>'
& $probe probe wasapi-exclusive '<Windowsの再生先ID>'
& $probe probe asio '<ASIOドライバー名>' --channels 1 2
& $probe list --portaudio $pa
& $probe probe wdm-ks '<WDM-KSの出力番号>' --portaudio $pa
```

WDM-KSを試す場合、公式PortAudioの `v19.7.0`（`147dd722548358763a8b649b3e4b41dfffbcfbb6`）をVisual Studio 2022とCMakeでx64ビルドする。`-DPA_USE_ASIO=OFF -DPA_USE_WDMKS=ON -DPA_BUILD_SHARED=ON -DPA_BUILD_STATIC=OFF` を指定し、生成した `portaudio_x64.dll` の絶対パスを `$pa` に設定する。試作ではASIOとWASAPIに公式NuGetのNAudio 3.3.0を使用した。SpkRouter本体への統合と配布時のライセンス判断は別工程とする。

[NAudioのWASAPI資料](https://github.com/naudio/NAudio/blob/v3.3.0/Docs/WasapiPlayer.md) · [NAudioのASIO資料](https://github.com/naudio/NAudio/blob/v3.3.0/Docs/AsioPlayback.md) · [PortAudioソース](https://github.com/PortAudio/portaudio/tree/v19.7.0)
