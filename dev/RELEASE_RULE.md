# 公開・配備

基準版の3成分は `Cargo.toml`、配布する版番号は `tool.json` の `version` に記載する。通常の次版では両方を更新する。Rustのビルドは製品定義の版をCLI・設定画面・管理IPC・実行ファイルのリソースに使う。Build-Installerは同じ版をInno Setup、更新・削除補助、配布台帳に渡す。版別資料は最初から `dev/history/` の対象版のフォルダーに置く。

通常回帰・変更箇所のGUI試験・Debug/Releaseビルド後に配備する。既存常駐は通常終了し、EXEと設定、未保存編集を退避して復元する。個人設定と既存Startupを保持し、移動時だけ起動先を追従させる。新規自動起動の登録は-Startupを明示した場合のみ。

```powershell
npm --prefix .\browser-extension ci
npm --prefix .\browser-extension run build
pwsh -NoProfile -File .\dev\scripts\Install-SpkRouter.ps1
```

ソースの公開前に追跡対象を検査する。release、target、tmp、dev/private、dev/temp、個人設定、録音、モデルは公開しない。元のVoiceMixerリポジトリの履歴は取り込まない。今回はユーザーの明示指示により専用Publicリポジトリを作成して公開する。署名・インストーラーは別の明示依頼として扱う。GitHub ReleasesへのZIP公開は2026-10-19の指示により実施する。

## 配布ZIP

```powershell
cd C:/develop/VoiceMixerSpkRouter
pwsh -NoProfile -File ./dev/scripts/Build-Portable.ps1
pwsh -NoProfile -File ./dev/scripts/tests/Test-PortablePackage.ps1 -Zip ./release/Publish/VoiceMixerSpkRouter-v1.0.9-windows-x64.zip -SmokeTest
```

配布専用の`target/portable`へx64 MSVC・CRT静的リンクでビルドする。ブラウザ拡張、利用手順、版とソースコミット、内部SHA-256一覧を同梱する。個人設定がある通常の配備先を梱包しない。Buildの`-SkipBuild`は既に検証した成果物の再梱包に限る。ソースコミットを確定してから最終ZIPを作る。

検証スクリプトはVisual Studioのdumpbinで外部CRT依存を拒否し、AMD64・内部と外部ハッシュ・拡張参照を確認する。`-SmokeTest`は利用中の常駐を通常終了・必要な未保存編集を退避してから実施し、別の空の日本語・空白入りフォルダーで初回起動、停止・2出力OFF、設定生成、再起動、正常終了を確認する。利用中の常駐と編集状態は検証後に戻す。これは新規Windows環境での音声実測やブラウザへの拡張登録を代替しない。

ZIPと`.zip.sha256`を同じ版のGitHub Releaseに添付する。タグのコミットとZIP内VERSION.txtを揃え、公開後にGitHubから再ダウンロードしてハッシュを照合する。Release配布物だけを添付し、設定・バックアップ・秘密情報・ビルドキャッシュは添付しない。

## KotorinToys向けインストーラ

Build-Installer.ps1が配布EXEと拡張をビルドし、自己完結型.NETの更新・削除補助を独立同梱してInno Setupを作成する。Prepare-Inno.ps1は署名・発行元・固定ハッシュを確認した専用コンパイラだけを使用する。出力はrelease/Installer/v<版>/。公開対象はsetup.exe、VoiceMixerSpkRouter-packages.json、VoiceMixerSpkRouter-SHA256SUMS.txtの3点。旧版相当fixtureは公開しない。

製品識別はtool.jsonに固定する。導入EXEはVoiceMixerSpkRouter.exe、開発EXEはvoicemixer-spk.exe。本体の修正・登録なしに、既存本体から導入できると報告しない。

Test-Management.ps1で本体互換IPC、Test-Installer.ps1で実setupの導入・更新・拒否・設定保持・削除・再導入を確認する。検証先はtmp配下の専用ディレクトリを使い、既存の正式導入があれば中止する。元の常駐と編集を保持・復元する。並行して他製品が本体設定を更新した場合は、全体ハッシュだけでSpkの変更と断定せず、製品IDと対象予約・操作記録を照合する。

公開前にソースをコミットし、同じコミットをVERSION.txtへ記載して最終梱包する。公開後は3 assetを再取得してハッシュ・容量・台帳・tag・コミットを照合する。今回は未署名の開発版で公開し、署名を依頼されたものとして扱わない。

## 訂正公開

軽微な不具合や配布物の訂正は元の `vX.Y.Z` ブランチで行う。最初の訂正では `tool.json` の配布版を `X.Y.Z.1` にし、以後は直近に公開した版の第4成分に1を加える。公開前の再ビルドは同じ番号を使い、一度公開した番号は再利用しない。`Cargo.toml` と `Cargo.lock` の基準版は3成分のままにする。訂正を今後の版にも引き継ぐ。

実公開は個別の指示を受けてから行う。事前にKotorinToysの3成分版で4成分対応が利用者に届いていることを確認する。旧Releaseの本文・タグ・通常版／開発版の区分を控え、旧Releaseを先に取り下げる。旧Gitタグを保持し、KotorinToys側の `config/withdrawn-releases.json` と公開索引を更新して旧版が候補から消えたことを確認する。

製品ID、InnoのAppId、配布形式、署名方針、公開区分を引き継ぐ。新しいタグは修正コミットに付ける。公開本文を訂正後の仕様・版・配布情報に合わせ、Windows用インストーラーを公開する場合はMicrosoft Edge向けのダウンロード手順を添える。GitHub ReleasesとKotorinToysで新しい配布物が選ばれることを確認する。公開するまでは旧版のダウンロードは休止し、導入済みの設定と履歴を保持する。

検証は初回版・訂正版の `--version`、管理IPC、Windowsのファイル版、導入登録、配布台帳を照合する。 `Test-Installer.ps1 -PreviousInstaller <旧setup> -PackageCatalog <台帳>` で、隔離した試験先への導入、上書き、設定・履歴保持を確認できる。既存の正式導入や常駐を検出した場合は試験を中止する。
