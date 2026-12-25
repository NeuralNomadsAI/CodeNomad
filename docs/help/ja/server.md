# スタンドアロンサーバー

家庭用サーバーのような、デスクトップアプリのないマシンで CodeNomad を動かし、ブラウザー、スマートフォン、デスクトップアプリから使います。プロジェクトとエージェントは、そのマシンに残ります。

## 実行・インストールする {#run}

1. [サーバーをインストール](download.md#standalone-server) し、[必要なもの](#prerequisites) を確認します。
2. プロジェクトがあるフォルダーに移動して起動します。

```sh
codenomad-rs serve --remote-control
```

3. 表示されたペアリングリンクを、スマートフォンかコンピューターで開きます。

この方法は [リモートコントロール](remote-control.md#headless-server) を使います。パスワードもポート開放も不要です。すべてのオプションは `codenomad-rs --help` で確認できます。`codenomad-rs` が `PATH` にない場合は、フルパスで起動してください。

### 同じマシンのブラウザーで使う {#local-browser}

```sh
codenomad-rs serve --generate-token
```

次に、表示されたトークンで [パスワードを設定](security.md#bootstrap) します。以後の起動では、`--generate-token` を外すか、毎回 `CODENOMAD_SERVER_PASSWORD` を設定します。

### 自分のネットワークで使う {#local-network}

`--remote-control` を付けない場合、サーバーにはパスワードが必要です。[パスワードを保存](security.md#bootstrap) するか、`CODENOMAD_SERVER_PASSWORD` を設定します。次に、サーバーの IP アドレスを指定して実行します。

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

続いて、[端末をペアリング](remote-access.md#headless-local-network) します。

### 動かし続ける {#keep-running}

ブラウザーを閉じても、サーバーは動き続けます。ターミナルを閉じるか Ctrl+C を押すと、サーバーもリモートコントロールも停止します。無人で動かし続けるには、システムのサービス管理機能を使い、パスワードをログや公開されるサービスファイルに残さないでください。

CodeNomad が停止していても、会話は OpenCode で続きます。ただし CodeNomad 独自の機能は、戻るまで待ちます。スケジュールした作業は [ミッション](missions.md) を参照してください。

## ホストを準備する {#prerequisites}

- OpenCode 2.6.7 以降。[OpenCode のセットアップ](opencode.md) を参照してください。
- サーバーの `PATH` にある Git。Windows では、WSL 内の Git だけでは足りません。
- プログラムの横の `public/` フォルダー。ダウンロードしたアーカイブに含まれています。[ソースからビルド](support.md#build-from-source) した場合は、そこに配置してください。

Node.js は不要です。Git がない場合は、開いたフォルダーでの会話だけが使え、Git とワークツリーの操作は失敗します。`PATH` を変えた後は、サーバーを再起動してください。

`--workspace-root` は開けるフォルダーを制限するもので、[エージェントにできること](security.md#host-boundary) は制限しません。

## アドレスとポート {#addresses}

起動時、サーバーは Local Connection URL と、ある場合は Remote Connection URL を表示します。表示されたとおりに使ってください。`127.0.0.1` や `localhost` を含むアドレスは、サーバー本体でのみ使えます。

HTTPS はポート 9898 を使い、HTTP を有効にした場合はポート 9899 を使います。そのポートが使用中の場合は、空いているポートを使います。自分で指定したポートは空いている必要があります。`0` は空きポートを選びます。

ほかの端末にサーバーを公開するには、[直接リモートアクセス](remote-access.md) を参照してください。

## 保守と更新 {#maintenance}

アーカイブからインストールしたサーバーでは、次を実行します。

```sh
codenomad-rs upgrade --check
codenomad-rs upgrade
```

`--check` は確認だけで、サーバーの実行中でも使えます。アップグレードする前にサーバーを停止し、その後で起動し直します。アップグレードは、ダウンロードの署名を確認してから、プログラムとその `public/` フォルダーを置き換えます。

自分でファイルを置き換える場合は、[更新](updates.md) を参照してください。OpenCode は現在のバージョンのまま動き続けます。

### 詳細と制限 {#upgrade-details}

- `stable`、`preview`、`alpha` を付けると、チャネルを選べます。指定しない場合は `CODENOMAD_UPDATE_FEED` を使い、それもなければインストール済みバージョンのチャネルを使います。`--upgrade` は `upgrade` と同じです。
- ソースからビルドしたサーバーや、署名のないプレビュー版は、自分でアップグレードできません。デスクトップアプリに属するサーバーは、アプリと一緒に更新されます。
- [署名済みのサービスインストール](../../../packages/server-rs/install/README.md) は、リリースを並べて保持します。その手順に従い、動作中やロールバック用のリリースを、その場で更新したり置き換えたりしないでください。
- 2 つのサーバーを分けるには、それぞれの `--config` に別々のフォルダーを指定します。同じフォルダーのファイルは、状態、パスワード、ペアリングした端末を共有します。OpenCode のデータは、いずれの場合も共有されます。

## 公開 CLI リファレンス {#cli-reference}

デスクトップアプリについては、[デスクトップアプリの起動引数](desktop.md#desktop-cli) を参照してください。

フラグは環境変数より優先されます。値は `--flag <value>` か `--flag=<value>` の形で指定します。スイッチは値を取りません。

| フラグまたはコマンド | 環境変数 | 既定値と効果 |
| --- | --- | --- |
| `-h, --help` | | ヘルプを表示します。 |
| `-v, --version` | | バージョンを表示します。 |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`。IP アドレスか `localhost`。HTTP は `127.0.0.1` のままです。 |
| `--https <enabled>` | `CLI_HTTPS` | `true`。HTTPS か HTTP のどちらかを有効にする必要があります。 |
| `--http <enabled>` | `CLI_HTTP` | `false`、`--http-port` を指定すると `true`。 |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898`。`0` は空きポートを選びます。 |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899`。`--http=false` でなければ HTTP を有効にします。`0` は空きポートを選びます。 |
| `--tls-key <path>` | `CLI_TLS_KEY` | 自分の PEM 秘密鍵。`--tls-cert` が必要です。 |
| `--tls-cert <path>` | `CLI_TLS_CERT` | 自分の PEM 証明書。`--tls-key` が必要です。 |
| `--tls-ca <path>` | `CLI_TLS_CA` | 任意の PEM チェーン。 |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | 生成する証明書に追加する名前や IP（カンマ区切り）。 |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | 現在のフォルダー。プロジェクトを開くためのルート。 |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`。ディスク全体を参照できます。 |
| `--config <path>` | `CLI_CONFIG` | `~/.config/codenomad/config.yaml`。フォルダーか YAML ファイル。 |
| `--log-level <level>` | `CLI_LOG_LEVEL` | `trace`、`debug`、`info`（既定）、`warn`、`error`。 |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | 設定フォルダーの `logs/server.log`。`stdout` はファイルを書きません。 |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`。保存したパスワードは、自分のユーザー名を保ちます。 |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | この実行にだけ使うパスワード。保存したものより優先します。 |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`。英数字、`_`、`-` 以外の文字は `_` になります。 |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`。サインイン用トークンを表示します（60 秒間、1 回のみ有効）。 |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`。リモートコントロールを開始します。パスワードは不要です。 |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`。パスワードをなくします。先に [リスク](security.md#transport) を読んでください。 |
| `--ui-dir <path>` | `CLI_UI_DIR` | プログラムの横の `public/`（macOS の `.app` では `Contents/Resources/public`）。 |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | 開発用。ローカル HTTP で画面をプロキシします（`--https=false --http=true`）。 |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | 受け付けますが、効果はありません。 |
| `upgrade [stable\|preview\|alpha] [--check]` | `CODENOMAD_UPDATE_FEED` | [更新](#maintenance) を参照してください。 |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | 実行中のサーバーの、1 回限りのペアリングリンクを表示します。リモートコントロール経由ですが、`--address` を付けるかトンネルがオフの場合は直接接続です。 |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | 7 日間有効（1 から 30 日）のトンネル招待を表示します。 |
| `pair --invites` | `CLI_CONFIG` | 招待を一覧にします。 |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | 招待を取り消します。`--with-devices` で端末も取り消します。 |

`--launch`（`CLI_LAUNCH`）は対応していないため、エラーで停止します。

`CLI_HTTPS` と `CLI_HTTP` は、`1`、`true`、`yes`、`y`、`on` でオンになります。`CLI_UNRESTRICTED_ROOT`、`CLI_UI_NO_UPDATE`、`CLI_LAUNCH`、`CLI_REMOTE_CONTROL`、`CODENOMAD_GENERATE_TOKEN`、`CODENOMAD_SKIP_AUTH` は、`1`、`true`、`yes`、`on` でオン、`0`、`false`、`no`、`off`、空、未設定でオフになります。大文字小文字と前後の空白は無視します。ほかの値の場合、`CLI_HTTPS` と `CLI_HTTP` はオフになり、残りの 6 つではサーバーが起動しません。

### デプロイ用の追加の環境変数 {#deployment-environment}

| 変数 | 効果 |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | リリースを確認するリポジトリ。既定は `NeuralNomadsAI/CodeNomad`。 |
| `CODENOMAD_REMOTE_CONTROL_API` | 自分でホストする中継の `http` または `https` のオリジン。 |
| `CODENOMAD_REMOTE_CONTROL` | `disabled` で [リモートコントロールをオフにします](remote-control.md#administrator-policy)。未設定や空の値は効果がありません。ほかの値では起動しません。 |
| `CODENOMAD_LOCKED_HOST` | [待ち受けアドレスを固定します](remote-access.md#administrator-policy)。空白だけの値では起動しません。`127.0.0.1` 以外のアドレスでは、HTTP のみでの起動はできません。 |
| `CODENOMAD_ALLOWED_ORIGINS` | [追加で受け付けるアドレス](remote-access.md#upgrading)。無効な項目があると起動しません。 |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | サインインの有効期限（秒）。既定は、未使用で `86400`、全体で `604800`。 |
| `NODE_EXTRA_CA_CERTS` | SideCar の HTTPS 用の追加の PEM 認証局。CodeNomad が起動する OpenCode サービスにも渡します。 |

## 設定と保存データの場所 {#storage}

設定フォルダー全体を、システムの権限で保護してください。以下のパスは、サーバーを実行するユーザーのホームフォルダーにあります。`--config` で場所を変えられます。

| データ | 場所 |
| --- | --- |
| 環境設定 | `~/.config/codenomad/config.yaml` |
| 状態 | `~/.config/codenomad/state.yaml` |
| 実行中のインスタンス | `~/.config/codenomad/instances/` |
| パスワード（ハッシュで保存） | 設定ファイルと同じ場所の `auth.json` |
| 証明書と秘密鍵 | `tls/` |
| リモートコントロールとペアリングした端末 | `remote-control-devices.json` |
| 一時プロジェクト | `temporary-workspaces.json` と `temporary-workspaces/` |
| パネル拡張機能と権限の記録 | `panel-extensions.json` と `permission-receipts/` |
| 会話とプロバイダーの接続 | CodeNomad のフォルダーではなく、OpenCode 自体の保存先 |
| デスクトップアプリの復元データ | Windows は `%LOCALAPPDATA%\CodeNomad\rune`、macOS は `~/Library/Application Support/CodeNomad/rune`、Linux は `~/.local/share/CodeNomad/rune`。[デスクトップ](desktop.md) を参照してください。 |

エージェントのコマンド用の環境変数は、[OpenCode のセットアップ](opencode.md#session-environment) で設定します。

## イベントと再接続 {#events}

接続が切れた後は、もう一度操作する前に、送信、削除、回答が実行されたかを確認してください。下書きと保留中のリクエストは残ります。[権限](permissions.md) と [トラブルシューティング](troubleshooting.md) を参照してください。
