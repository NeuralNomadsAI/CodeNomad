# CodeNomad をインストールする

アプリをインストールし、OpenCode の準備を確認して、最初のフォルダーを開きます。お使いのシステム用のファイルは [ダウンロード](download.md) から入手してください。

**サーバーとその Web インターフェースだけを使いたい場合は、**[スタンドアロンサーバー](server.md) に進んでください。

## アプリをインストールする {#desktop-downloads}

| お使いのシステム | 手順 |
| --- | --- |
| Windows | インストーラーを実行します。 |
| macOS | アーカイブを展開して `CodeNomad.app` を開きます。macOS にブロックされた場合は、[デスクトップアプリが起動しない](troubleshooting.md#desktop-launch) を参照してください。 |
| Linux | [AppImage に実行権限を付けて](#linux-install)、実行します。 |
| Android | [APK をインストール](mobile.md#android-app)してから、CodeNomad を実行しているコンピューターとペアリングします。 |
| iPhone、iPad | iOS 16 以降が必要です。[アプリをサイドロード](mobile.md#ios-app)してから、同じ方法でペアリングします。 |

Windows、macOS、Linux のアプリには CodeNomad サーバーが含まれていて、Node.js も npm も不要です。OpenCode と Git は別にインストールします。[Web プレビューとエージェントのブラウザー操作](browser-sidecars.md#signins-automation) はシステムによって異なります。

## Linux にインストールする {#linux-install}

ダウンロード先のフォルダーで、実際のプロセッサー（`x64` または `arm64`）とバージョンを指定して実行します。

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

FUSE がない場合は、次のように実行します。

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

画面表示や FUSE のエラーは、[Linux のグラフィックと FUSE](troubleshooting.md#linux-graphics) を参照してください。

## 初回の起動 {#first-launch}

1. **OpenCode を確認します。** **設定 → OpenCode** を開きます。OpenCode がない場合は、**OpenCode をインストールして起動** を選びます。お使いの OpenCode が 2.6.7 より古い場合は、そこに表示される更新か置き換えを利用してください。
2. Git がなければ **Git をインストール** します（[必要なもの](#requirements) を参照）。
3. **設定 → プロバイダー** で **モデルのプロバイダーを接続** します。[プロバイダーを接続する](providers.md#connect) を参照してください。
4. **フォルダーを開きます。** 空のタブの **参照** で **このコンピューター** を選び、プロジェクトのフォルダーを指定して **開く** を選びます。

次に **新しいセッション** を選んで、[会話](conversations.md) を始めます。

OpenCode が古くてフォルダーが開けない場合は、**OpenCode 設定を開く** を選んで更新し、**再試行** を選びます。使うインストールを指定したり、OpenCode サービスを再起動したりするには、[OpenCode のセットアップ](opencode.md) を参照してください。

## 必要なもの {#requirements}

- フォルダーがあるコンピューターに **OpenCode 2.6.7 以降**。より新しい [バージョン](opencode.md#versions) も使えます。
- ワークツリー、変更、コミットのために、同じコンピューターに **Git** があり、`PATH` が通っていること。CodeNomad には含まれていません。Git がなくても [エージェントとの会話](projects.md#initialize-git) はできます。

Windows に Git を入れるには、[Git for Windows](https://gitforwindows.org/) を使い、コマンドラインとほかのソフトウェアからの利用を許可してください。WSL の中だけに入っているものは対象になりません。macOS と Linux では [Git の手順](https://git-scm.com/downloads) に従ってください。

Windows では、Git をインストールしたり `PATH` を変えたりした後に、**設定 → 情報 → トラブルシューティング → サーバーを再起動** を選んでください。macOS と Linux では、すでに `PATH` にあるフォルダーに入れた Git は再起動なしで使えます。`PATH` を変えた後は、同じ場所で **サーバーを停止** を選び、コンピューターからサインアウトし、サインインし直して CodeNomad を開いてください。

CodeNomad を自分でコンパイルする場合は、[ソースからビルドする](support.md#build-from-source) を参照してください。

## ブラウザーで使う {#browser-install}

デスクトップアプリがないサーバーでは、[スタンドアロンサーバー](server.md) を実行し、同じマシンに OpenCode と Git を入れます。CodeNomad を実行しているコンピューターに別の端末から接続するには、[リモートコントロール](remote-control.md) か [直接アクセス](remote-access.md) を使います。

## CodeNomad 1.x からのアップグレード {#upgrade-v1}

CodeNomad 2 は、データを削除せずに、デスクトップのタブと設定を引き継ぎます。Windows では、インストーラーが実行中の 1.x を終了し、1.x 本体とそのショートカットを置き換えます。先に作業を保存してください。ポータブル版 1.x のフォルダーは、CodeNomad 2 が動作することを確認してから自分で削除してください。

2.0.x から更新する場合は、[CodeNomad 2.0.x からの更新](updates.md#from-2-0) を読んでください。
