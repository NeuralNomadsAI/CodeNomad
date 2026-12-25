# バグの報告とソースからのビルド

うまく動かないときは、まず [トラブルシューティング](troubleshooting.md) を確認してから、報告してください。

## バグを報告する {#report-a-bug}

1. **設定 → 情報 → 診断** を開きます。
2. **バグを報告** を選ぶと、GitHub のフォームが開きます。
3. 何をしたか、何を期待したか、何が起きたかを書き、内容を確認して送信します。

フォームには、CodeNomad と OpenCode のバージョン、システム、アプリの情報が入力されます。**クリップボードにコピー** と **.txt をダウンロード** では、より詳しい報告が得られますが、ローカルのパスやネットワークアドレスを含むことがあります。添付する前に非公開の情報を取り除き、スクリーンショットとログに秘密情報がないか確認してください。

## コミュニティとリリース {#community}

| 場所 | 用途 |
| --- | --- |
| [Issue](https://github.com/NeuralNomadsAI/CodeNomad/issues) | 検索してから、バグの報告や機能の要望をします。 |
| [プルリクエスト](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | 変更を追い、提案します。 |
| [ダウンロード](download.md) | 最新の安定版。 |
| [すべてのリリース](https://github.com/NeuralNomadsAI/CodeNomad/releases) | プレビュー版とリリースノート。 |
| [ソースコード](https://github.com/NeuralNomadsAI/CodeNomad) | [MIT ライセンス](../../../LICENSE)。 |

OpenCode 自体の設定は、[OpenCode のドキュメント](https://opencode.ai/v2/docs/) を参照してください。

## ソースからビルドする {#build-from-source}

[リポジトリ](https://github.com/NeuralNomadsAI/CodeNomad) の `dev` ブランチをクローンし、[BUILD.md](../../../BUILD.md) に従って、プラットフォームごとのツールとコマンドを確認してください。

### ビルドと検証 {#build-and-validate}

変更に対して実行するチェックは、[CONTRIBUTING.md](../../../CONTRIBUTING.md) にあります。

## パッケージ構成と貢献 {#contribute}

まず Issue でアイデアを相談し、次に `dev` 宛てのプルリクエストを開いてください。動作が変わる場合は、ヘルプページも更新します。[CONTRIBUTING.md](../../../CONTRIBUTING.md) にプロジェクトの構成が書かれています。
