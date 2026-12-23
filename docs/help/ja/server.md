# スタンドアロンサーバー

プロジェクトとツールがある場所で `codenomad-rs` を実行し、WebAssembly ブラウザーワークスペース、Android または iOS のアプリ、あるいはデスクトップクライアントから接続します。

ブラウザーやモバイルからアクセスしても、実行はホストから移りません。

## ホストを準備する {#prerequisites}

1. サーバーの完全なアーカイブを展開するか、[ソースからビルド](support.md#build-from-source)して `public/`（WebAssembly UI）と `plugins/`（同梱の OpenCode プラグイン）を `codenomad-rs` と同じディレクトリに置きます。`codenomad-rs` の実行に、ホスト上の Node.js ランタイムは不要です。
2. **バックエンドプロセスの PATH** に Git を配置します。WSL 内だけの Git では Windows バックエンドの要件を満たしません。
3. OpenCode をインストールまたは選択します。必須の最低バージョンは **2.4.2** です（**2.6.7** 推奨）。[OpenCode のセットアップ](opencode.md)を参照してください。
4. サーバーを起動するフォルダーを選ぶか、`--workspace-root` を明示します。

Git がない場合、会話は明示的に開いた物理フォルダー内だけで利用でき、Git とワークツリー操作は失敗します。Git をインストールし、PATH 変更後にバックエンドを再起動してください。ワークスペースルートは開く／参照する範囲の制限であり、エージェント実行の制限ではありません。[セキュリティ](security.md)を参照してください。

## 実行・インストール {#run}

ヘッドレスサーバーをペアリング済み端末で利用するには、[リモートコントロール](remote-control.md#headless-server)または[ローカルネットワーク上のヘッドレスサーバー](remote-access.md#headless-local-network)を参照してください。

ワークスペースのディレクトリから、展開した実行ファイルをフルパスで指定し、使い捨てのローカル初期設定トークンを使って起動します。下のパスは実際のパスに置き換えてください。Windows PowerShell では `& "C:\path\to\codenomad-rs.exe"` を使います。

```sh
"/path/to/codenomad-rs" serve --generate-token
```

既定では、`codenomad-rs` はバイナリに隣接する `public/`（macOS `.app` バンドル内では `Contents/Resources/public`）から WebAssembly UI バンドルを配信します。別の UI バンドルディレクトリを指定するには `--ui-dir <path>` を渡します。

1. ホスト上のブラウザーで `<Local Connection URL>/auth/token#<token>` を開きます。表示された **Local Connection URL** を使い、`<token>` を `CODENOMAD_BOOTSTRAP_TOKEN:` の後に表示された値に置き換えます。その後、[永続的なサーバーパスワードを保存](security.md)します。
2. 以後の起動では `--generate-token` を省くか、毎回 `CODENOMAD_SERVER_PASSWORD` を指定します。
3. 同じ実行ファイルのパスに `--help` を付けてオプションを確認します。

`codenomad-rs` はフォアグラウンドで実行します。ターミナルを閉じるか Ctrl+C を送ると、そのバックエンドとリモートコントロール接続が停止します。無人で利用可能にするには、設定、作業ディレクトリ、環境、再起動ポリシーを明示して、OS のプロセス／サービス管理機能から同じコマンドを実行してください。サービスログや公開されたユニットファイルに秘密情報を入れないでください。

ブラウザーを閉じても、スタンドアロンのバックエンドは動き続けます。プロジェクトタブを閉じると接続がすぐに解除され、CodeNomad は対応するサーバー上のワークスペースレコードの削除をバックグラウンドで試みます。**前回の状態を復元**ではクライアントに保存した状態からタブを開き直します。ブラウザーのページを離れる際に、CodeNomad がその状態を保存し、古いレコードの削除をバックグラウンドで要求する場合があります。CodeNomad のバックエンドが終了しても OpenCode のセッションは続きます。バックエンドに依存する機能は CodeNomad が復帰するまで利用できません。ネイティブのスケジュールの独立したライフサイクルについては、[ミッション](missions.md)を参照してください。

## アドレスとポート {#addresses}

起動時に **Local Connection URL** と **Remote Connection URL** を表示します。HTTP のみの場合、**Remote Connection URL** はループバックリスナーの `localhost` 別名です。表示されたスキームとポートを使用してください。ループバックアドレスにはホスト上からのみ接続でき、LAN アドレスには経路とファイアウォールの許可が必要です。

HTTPS はポート **9898** を優先します。非公開の HTTP リスナーには既定で OS がポートを割り当てます。HTTP を明示的に有効にした場合のみ **9899** が優先されます。ポートを指定せず優先ポートが使用中の場合は、OS が別のポートを割り当てます。ゼロ以外のポートを明示した場合はフォールバックせず、`0` は OS に割り当てを任せます。ポートは 0〜65535 の整数を受け付けます。

リスナーの公開、証明書、他のデバイスのペアリングについては [直接リモートアクセス](remote-access.md) を参照してください。受信ポートを開けずに接続するには[リモートコントロール](remote-control.md)を使います。

## 公開 CLI リファレンス {#cli-reference}

デスクトップアプリ（`CodeNomad`）を起動する場合は、`--new-window`、デスクトッププロファイル、実行ファイルの例について[デスクトップの起動引数](desktop.md#desktop-cli)を参照してください。以下の表はスタンドアロンの `codenomad-rs` サーバーバイナリ用です。

フラグは対応する環境変数より優先します。値を取るフラグは `--flag <value>` または `--flag=<value>` を受け付け、スイッチは値を取りません。HTTPS/HTTP の値は、大文字小文字を区別せず `1`、`true`、`yes`、`y`、`on` を有効と認識します。明確にするため `true`／`false` を明示してください。

**厳密なブール値を取る環境変数**（`CLI_UNRESTRICTED_ROOT`、`CLI_UI_NO_UPDATE`、`CLI_LAUNCH`、`CLI_REMOTE_CONTROL`、`CODENOMAD_GENERATE_TOKEN`、`CODENOMAD_SKIP_AUTH`）は、`1`、`true`、`yes`、`on` でスイッチを有効にします。大文字・小文字と前後の空白は無視されます。`0`、`false`、`no`、`off`、空または空白のみの値、未定義の変数ではスイッチは無効のままです。それ以外の値では、対応する CLI フラグを指定してもサーバーは起動しません。CLI フラグは、有効な無効化値より優先してスイッチを有効にします。それ以外の場合は下表の既定値 `false` が適用されます。

| フラグまたはコマンド | 環境変数 | 既定値と効果 |
| --- | --- | --- |
| `-h, --help` | — | ヘルプを表示して終了。 |
| `-v, --version` | — | サーバーバージョンを表示して終了。 |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`。`localhost` は IPv4 ループバックに正規化。IP アドレスである必要があり、IPv6 ゾーン識別子は拒否。HTTP は常に `127.0.0.1` のみにバインド。 |
| `--https <enabled>` | `CLI_HTTPS` | `true`。HTTPS リスナー。HTTPS と HTTP の少なくとも一方を有効にする必要があります。 |
| `--http <enabled>` | `CLI_HTTP` | `false`（`--http-port` 指定時は `true`）。`true` にするとループバック HTTP ポートを選べます。それ以外は OS が非公開リスナーのポートを割り当てます。 |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` を優先。`0` は自動。 |
| `--http-port <number>` | `CLI_HTTP_PORT` | ループバック HTTP ポートを指定し、`--http=false` でない限り HTTP を有効にします。`9899` を優先し、`0` は自動割り当てです。無効な値を指定すると、`--http=false` でも起動しません。 |
| `--tls-key <path>` | `CLI_TLS_KEY` | 未設定。PEM 秘密鍵。`--tls-cert` が必要。 |
| `--tls-cert <path>` | `CLI_TLS_CERT` | 未設定。PEM 証明書。`--tls-key` が必要。 |
| `--tls-ca <path>` | `CLI_TLS_CA` | 未設定。指定証明書用の任意の PEM CA チェーン。 |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | 未設定。生成証明書用の追加 DNS 名／IP をカンマ区切りで指定。 |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | プロセスの作業ディレクトリ。ワークスペースを開くルートとして使うローカルの絶対ディレクトリ。 |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`。ファイルシステム全体の参照を許可。エージェントのサンドボックス設定ではありません。 |
| `--config <path>` | `CLI_CONFIG` | 解決される有効な既定値は `~/.config/codenomad/config.yaml`。明示配置にはディレクトリまたは YAML ファイルを指定可能。 |
| `--log-level <level>` | `CLI_LOG_LEVEL` | サーバーログの最低レベル。`trace`、`debug`、`info`（既定）、`warn`、`error`。 |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | サーバーのログファイル。既定は設定ディレクトリ配下の `logs/server.log`。`stdout` を指定するとファイルへの記録が無効になります。 |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`。実行時認証ユーザー名。実行時パスワードで上書きされなければ、保存済み認証ファイルは保存済みユーザー名を保持。 |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | 未設定。実行時のみのパスワード。管理対象の認証ファイルより優先。 |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`。英数字、`_`、`-` 以外の文字は `_` に置換。 |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`。使い捨てで 60 秒有効のローカル初期設定トークンを表示。 |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`。パスワードなしでリモートコントロールを開始。標準出力がターミナルに接続されている場合は、使い捨てのペアリングリンクと QR コードを表示。 |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | サーバーが稼働しているホストの端末でサーバーユーザーとして実行し、新しい 1 回限りのペアリングリンクと QR コードを表示します。既定では稼働中のリモートコントロールのトンネルを使い、トンネルがなければ推奨の直接 HTTPS アドレスを使います。`--address` で直接 HTTPS アドレスを指定でき、トンネル稼働中でも直接リンクを発行します。`serve` と同じ設定を使用してください。 |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | 使い切りのトンネル招待リンクと QR コードをターミナルに表示します。既定は 7 日、指定範囲は 1〜30 日です。 |
| `pair --invites` | `CLI_CONFIG` | 招待名、作成日時、有効期限、使用状況、最終使用日時を一覧表示します。 |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | 招待を取り消します。`--with-devices` を付けると、その招待でペアリングした端末のアクセスも取り消します。 |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`。ループバック HTTP のパスワード認証のみ省略します。直接 HTTPS と OpenTunnel では引き続きペアリング済みの端末が必要です。[セキュリティ](security.md)を参照してください。 |
| `--ui-dir <path>` | `CLI_UI_DIR` | バイナリ隣の `public/`（macOS `.app` バンドルでは `Contents/Resources/public`）。明示指定するとその WebAssembly UI バンドルを配信。 |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | 未設定。ローカル HTTP リスナー経由で UI をプロキシ。開発には `--https=false --http=true` を使用。HTTPS リスナーは開発 UI をプロキシしません。 |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | CLI 互換性のために受け付け。`codenomad-rs` は同梱の UI または `--ui-dir` を直接配信します。 |

`--launch`（`CLI_LAUNCH`）は `codenomad-rs` ではサポートされておらず、指定するとエラーで終了します。ポータブルアーカイブから展開したサーバーには `--upgrade [stable|preview|alpha]`（または `codenomad-rs upgrade [stable|preview|alpha] [--check]`）を使用します。更新は実行ファイルと、同じディレクトリ内の `public/` と `plugins/` を置き換えます。サーバーの稼働中でも `--check` は実行できます。更新を適用する前にサーバーを停止し、適用後に起動し直してください。どちらのモードにもビルド時に埋め込まれた更新用公開鍵（`TAURI_UPDATER_PUBKEY`）が必要で、鍵がないソースビルドや未署名の Preview ビルドは確認前に終了します。安定版にはマニフェストの分離署名 `latest-rune.json.sig` が必須で、プレリリースでは存在する場合に検証します。すべての更新チャンネルで、インストール前にアーカイブの署名を検証します。

### 追加の配備用環境変数 {#deployment-environment}

| 変数 | 既定値と範囲 |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad`。リリース提示の問い合わせ先リポジトリ。 |
| `CODENOMAD_REMOTE_CONTROL_API` | 未設定ならホスト型 OpenTunnel API。セルフホストのリレー配備には `http`/`https` オリジンを指定。 |
| `CODENOMAD_REMOTE_CONTROL` | 未設定または空なら管理者ポリシーなし。`disabled` はリモートコントロールを無効にします（[ポリシー](remote-control.md#administrator-policy)）。大文字・小文字の違いと前後の空白は無視されます。空白のみの値を含め、それ以外の値では起動しません。 |
| `CODENOMAD_LOCKED_HOST` | 未設定または空の場合、アドレスは固定されません。空白のみでは起動しません。固定アドレスは `--host`、`CLI_HOST`、待ち受け設定より優先されます（[ポリシー](remote-access.md#administrator-policy)）。HTTP は `127.0.0.1` のままです。`0.0.0.0` などループバック以外のアドレスを固定すると、HTTP 専用のスタンドアロンサーバーは起動しません。 |
| `CODENOMAD_ALLOWED_ORIGINS` | 正確な HTTP(S) オリジンのカンマ区切り一覧。不正な項目があると起動しません。条件を満たす HTTPS オリジンだけがペアリング先に追加されます。[許可するオリジン](remote-access.md#upgrading)を参照してください。 |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | 直接セッションの有効期限（秒単位の正の整数。既定値：アイドル `86400`、絶対 `604800`）。 |
| `NODE_EXTRA_CA_CERTS` | SideCar のアップストリーム HTTPS 検証用に読み込み、不足している OpenCode デーモンを起動するときにも渡される任意の追加 PEM CA ファイル。既に稼働中のデーモンは変更しません。 |

## 設定とストレージの管理元 {#storage}

以下の既定パスはバックエンドユーザーのホームを使用します。`--config` でディレクトリを明示すると設定ベースが変わり、YAML ファイル名を指定すると、そのファイルと隣接する状態／ストレージが選ばれます。1 つの配備には意図した 1 つの設定識別を使用し、ディレクトリ全体を OS 権限で保護してください。

| 管理元／データ | 既定の場所または規則 |
| --- | --- |
| 安定した CodeNomad 設定 | `~/.config/codenomad/config.yaml` |
| 可変の CodeNomad 状態 | `~/.config/codenomad/state.yaml` |
| CodeNomad インスタンスのメタデータ | `~/.config/codenomad/instances/` |
| パスワードハッシュ | アクティブな YAML 設定の隣の `auth.json`。アプリ管理。 |
| 生成 TLS 証明書と秘密鍵 | 設定ベース配下の `tls/`。 |
| リモートコントロールのルート、有効化の選択、端末ハッシュ | 設定ベース配下の `remote-control-devices.json`。 |
| 一時ワークスペースの登録簿とフォルダー | 同ベース配下の `temporary-workspaces.json` と `temporary-workspaces/`。 |
| インストール済みの HTML パネル拡張機能と権限の記録 | 同ベース配下の `panel-extensions.json` と `permission-receipts/`。 |
| OpenCode の会話、メッセージ、サービス登録、プロバイダー接続 | CodeNomad インスタンスディレクトリではなく、実行ホスト上の OpenCode 自身のグローバルストレージ。 |
| デスクトップの復元状態 | `<localData>/CodeNomad/rune/`（Windows では `%LOCALAPPDATA%\CodeNomad\rune`、macOS では `~/Library/Application Support/CodeNomad/rune`、Linux では `~/.local/share/CodeNomad/rune`）。プロファイル／ウィンドウの範囲は[デスクトップ](desktop.md)を参照。 |

起動環境は新たに起動したデーモンだけに影響します。 これとは別に、設定した完全なセッション環境は、各プロンプト、カスタムコマンド、セッションシェルリクエストの前に適用されます。 設定を表示・編集するだけでは適用しません。 [OpenCode のセットアップ](opencode.md)を参照してください。

## イベントと再接続 {#events}

再接続は、応答が消失した送信、削除、回答、その他の変更操作を繰り返す許可ではありません。 まず結果の状態を確認してください。 復旧が不完全なら、既知の保留リクエストと下書きを保持します。 [権限](permissions.md)と[トラブルシューティング](troubleshooting.md)を参照してください。

## 保守と更新 {#maintenance}

CodeNomad のデータを分離するには、`--config` に別のディレクトリを指定します。同じディレクトリにある名前の異なる YAML ファイルは `state.yaml`、`instances/`、`auth.json`、`remote-control-devices.json` を共有します。OpenCode のストレージは引き続き共有されます。**設定 → 情報 → 更新 → アップデートチャネル** はアプリ内に表示される更新候補を切り替えます。スタンドアロンの `upgrade` コマンドは、チャンネル引数、有効な `CODENOMAD_UPDATE_FEED`、インストール済みバージョンのラベルの順で参照します。

ポータブルサーバーを手動で更新するには、実行中のプロセスを停止します。同じリリースの `codenomad-rs` バイナリと `public/`、`plugins/` ディレクトリにまとめて置き換えるか、同じソースリビジョンから 3 つとも再ビルドします。目的の設定とフラグでサーバーを起動し直してください。共有 OpenCode サービスは現在のバージョンで稼働し続けます。[署名付きユーザーサービスとしてインストールした場合](../../../packages/server-rs/install/README.md)は、複数のリリースを並行して配置するサービス用の更新手順を使います。使用中のリリースとロールバック先は変更せず、これらのディレクトリ内で上書き更新や手動の置き換えを行わないでください。

デスクトップと Android の保守は[更新](updates.md)、ソースビルドコマンドは[ソースからビルドする](support.md#build-from-source)、プロバイダープランの使用量は[プロバイダー](providers.md)を参照してください。
