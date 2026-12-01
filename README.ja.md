<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>手元の環境で管理する AI 研究ワークスペース。</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <strong>日本語</strong> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena はモデルとのチャット、Research Bot、プロジェクト、研究成果を一つのデスクトップアプリにまとめます。Research Inspector の **Team**、**Flow**、**Results**、**Tools** で、委任したタスクや実行の流れを確認し、成果物をダウンロードできます。モデル、プラグイン、MCP、スキル、デバイスはワークスペースと Settings で管理します。リモートモデルを使うと、推論に必要な入力はプロバイダーに送られます。

## ブラウザー版の実行デモ

![Athena が CSV と回路ファイルを処理し、ワークフローと保存済みの結果を表示する様子。](ui-evidence/recordings/athena-live-workflow.gif)

Linux で動作する Athena のブラウザーホストを録画しました。CSV と RC 回路の処理で平均 **19 mV**、時定数 **1 ms** を算出し、保存した統計をブラウザーからダウンロードしました。モデルの応答にはテスト用の応答を使用しました。[ブラウザー受け入れテスト](athena-backend-handoff/athena-codex-ui/qa/chat-browser-test.mjs)

## クイックスタート

**Athena v0.2.0 開発者プレビュー**は公開準備中です。v0.0.1 にはソースアーカイブがあり、デスクトップインストーラーと各配布チャネルは公開待ちです。[GitHub Releases](https://github.com/yanaire/athena/releases) · [統合版の受け入れ記録](docs/integration/unified-engineering-release-acceptance.md)

M7 の Native Rust 候補は、Apple Silicon と Windows x64 で `npm run desktop:build:native` を使って個別にビルドできます。公開には、プロバイダー機能とワークスペース移行の同等性、実機インストール、再配布条件の確認が必要です。[M7 の進捗とビルド手順](docs/native-engine/m7-cutover.md)

macOS または Linux で試すには、Node.js 24.22.3、Python 3、ストリーミングとツール呼び出しをサポートする OpenAI 互換サーバーが必要です。接続先とモデル ID は実際の値に置き換えてください。

```sh
npm ci --ignore-scripts
python3 athena-backend-handoff/athena-codex-ui/build.py
ATHENA_ENDPOINT=http://127.0.0.1:8080/v1 ATHENA_MODEL=athena-local npm start
```

<http://127.0.0.1:4317> を開き、**Settings → Models & connections** でモデルを選び、接続を確認してプロファイルを保存します。プロジェクトを開くか作成し、研究チャットを始めます。Windows PowerShell の手順と他のプロバイダーは[ソースからのインストール](docs/installation.md)と[モデルの設定](docs/model-providers.md)を参照してください。

## デスクトップのインストールと対応環境

| プラットフォーム | ソースからのビルド | 配布予定 |
| --- | --- | --- |
| macOS 13.5 以降 · Apple Silicon | `npm run desktop:build` | Apple Silicon 用 DMG |
| Windows 10/11 x64 | `npm run desktop:build:windows` | NSIS `-setup.exe` |
| Linux | ブラウザーホストと開発テスト | インストーラー対象外 |

[ビルドの前提条件](docs/installation.md)を満たした実機でビルドします。macOS では `Athena.app` 全体を「アプリケーション」にコピーし、Finder、Launchpad、Spotlight のいずれかで開きます。Windows では生成された NSIS インストーラーを実行して、スタートメニューの **Athena** を開きます。.NET Framework 4.8 以降と WebView2 が必要です。公開配布物でのインストール、更新、削除はプラットフォームごとの検証が必要です。

| 配布チャネル | 現在の状況 |
| --- | --- |
| npm / Bun | `@yanaire/athena` は公開待ち |
| Homebrew | `yanaire/tap/athena` Cask は公開待ち |
| WinGet | `Yanaire.Athena` は公開登録待ち |
| GitHub Releases | v0.0.1 はソースのみ。デスクトップ版の公開後に対象のインストーラーと SHA-256 を確認できます。 |

公開予定のランチャーの `athena doctor` は、対応環境とインストール状況を診断します。公開までは[ビルドの前提条件](docs/installation.md)と[既知の制限](docs/known-limitations.md)を参照してください。

### 初回起動、セキュリティ、データの保持

- **macOS.** 候補ビルドにはアドホック署名が付いており、Apple の公証は受けていません。Gatekeeper の警告が出たら配布元と SHA-256 を確認し、Apple の案内に従ってください。[Apple サポート](https://support.apple.com/ja-jp/102445)
- **Windows.** 候補の NSIS インストーラーは未署名です。SmartScreen や Smart App Control が警告またはブロックする場合があります。発行元と公開済みの SHA-256 を確認してください。[Microsoft の案内](https://support.microsoft.com/en-us/windows/security/windows-security/app-browser-control-in-the-windows-security-app)
- **更新と削除.** インストール時と同じ配布チャネルを使います。ソースビルドの場合、macOS ではアプリを入れ替えます。Windows では新しい NSIS インストーラーで更新し、「インストールされているアプリ」から削除できます。先にバックアップを取ってください。Pi の既定の保存先は `~/.athena/workspace` で、`ATHENA_DATA_DIR` で変更できます。Native Rust の保存先と指定したプロジェクトフォルダーも維持してください。[プライバシーとデータ](PRIVACY.md)

## エンジニアリングプラグインと Surfaces

既定のエンジンは Pi です。Native Rust を選択すると Engineering SDK と付属の Surfaces を利用できます。[SDK ガイド](docs/engineering/README.md)の `athena-native plugin` コマンドでカタログを確認し、承認した CPython 3.12 または対応するローカル実行ファイルを使って指定バージョンをインストールし、プロジェクトで有効化します。実行ごとに入力と権限を確認して承認します。[対応表](docs/engineering/support.md)には Linux での実行結果、macOS の検証待ち項目、Windows で `unsupported` になるパックが記載されています。

[開発](docs/development.md) · [既知の制限](docs/known-limitations.md) · [Apache-2.0 ライセンス](LICENSE) · [第三者の通知](THIRD_PARTY_NOTICES.md) · [公開前の確認項目](docs/oss-preview-status.md) · [配布の準備](docs/desktop-distribution.md)
