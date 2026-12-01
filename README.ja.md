<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>手元で管理する AI 研究ワークスペース。</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <strong>日本語</strong> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena v0.2.0 **Native Rust Developer Preview** は、Native Rust Engine を標準かつ唯一のデスクトップ実行環境として使用します。デスクトップに Pi SDK や Node.js サイドカー（`athena-node`）は含まれません。

- **モデルとネットワーク。** OpenAI Chat Completions / Responses、Anthropic、Gemini、Azure、Ollama など15のアダプターに対応します。Credential Broker は OS のファイル権限で認証情報ファイルへのアクセスを制限します。マルチモーダル入力の画像処理はすべて Rust で行います。モデルプロバイダーと HTTP MCP はエンタープライズプロキシとカスタム CA 証明書に対応する共通ネットワークポリシーを使います。リモート推論の入力は選択したプロバイダーに送信されます。
- **研究ワークフロー。** Research Bots に数値ミッションを委任し、Team で進行状況を追い、Research Inspector で測定値と引用を確認できます。原稿エディターで下書きを開き、PDF.js で PDF をプレビューできます。
- **ツールとエンジニアリング。** MCP サーバーを stdio または Streamable HTTP で接続し、QuickJS と Python WASI Code Mode を実行して、Engineering Surfaces で結果を確認できます。[Engineering SDK](docs/engineering/README.md)

## Native デスクトップワークスペース

![合成 EMG 研究計画と記録された作業者・査読者の実行を表示する Native Research Inspector。](docs/integration/evidence/native-research-board.png)

パッケージ済みの Native デスクトップフロントエンドを Chromium で動かし、制御された Tauri 応答で合成 EMG 研究の記録を表示した画面です。Research Inspector では研究計画、測定値、検証状況を確認できます。原稿エディターには引用した根拠とレビュー結果が表示され、PDF.js で生成済みの原稿 PDF を確認できます。[原稿エディターのキャプチャ](docs/integration/evidence/native-manuscript-editor.png) · [キャプチャの証拠](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [インストール版の受け入れとベンチマーク](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [セキュリティとライセンスの確認](docs/release/v0.2.0-security-license-clearance.md)

## クイックスタート

### オプション A — リリースインストーラーまたはランチャー

公開版 v0.2.0 Developer Preview は準備中です。公開後、GitHub Releases から Apple Silicon DMG または Windows x64 NSIS `-setup.exe` を選びます。既存の v0.0.1 リリースはソースアーカイブのみです。[GitHub Releases](https://github.com/yanaire/athena/releases)

ランチャーとパッケージメタデータはリポジトリに準備されていますが、外部レジストリへの公開はこれからです。[配布手順](docs/desktop-distribution.md)

| チャネル | 公開後のコマンド |
| --- | --- |
| npm または Bun | `npx @yanaire/athena` または `bunx @yanaire/athena`。Developer Preview タグを指定するには、パッケージ名の末尾に `@preview` を付けます。 |
| Homebrew | `brew install --cask yanaire/tap/athena` |
| WinGet | `winget install Yanaire.Athena` |

### オプション B — ソースからビルド

対象 OS で Node.js 24 以降、Python 3、Rust とプラットフォーム用ツールを用意します。macOS は Xcode Command Line Tools、Windows は Visual Studio C++ ビルドツールと Windows SDK が必要です。Apple Silicon では次を実行します。

```sh
npm ci --ignore-scripts && npm run desktop:build
node scripts/check-macos-dmg.mjs
```

最初のコマンドで `Athena.app` をビルドし、次のコマンドでソースビルドの DMG を作成・確認します。Windows x64 では `npm ci --ignore-scripts` の後に `npm run desktop:build:windows` を実行します。Native CLI のヘルプは `cargo run -p athena-cli -- --help` で表示できます。

アプリを開き、**Settings → Models & connections** でワークスペースのモデルを設定して接続を確認します。

## 対応プラットフォーム

| プラットフォーム | v0.2.0 デスクトップ配布 |
| --- | --- |
| macOS 13.5 以降 · Apple Silicon（ARM64） | DMG 対象。`npm run desktop:build` で `Athena.app` を作り、その後ローカル DMG を作成します。Intel Mac（x86_64）は非対応です。 |
| Windows 10/11 x64 | NSIS `-setup.exe` 対象。`npm run desktop:build:windows` でビルドします。`.NET Framework 4.8` 以降と WebView2 が必要です。 |
| Linux | Native CLI、Rust ワークスペーステスト、ブラウザー UI QA 用の開発環境。v0.2.0 のデスクトップインストーラーはありません。 |

Windows では外部 Engineering SDK ソルバー向けの管理された子プロセス隔離は `unsupported` と報告されます。[Engineering 対応表](docs/engineering/support.md)

### 初回起動とインストーラーの確認

macOS Developer Preview は **ad hoc 署名**で、Apple の公証を受けていません。Windows NSIS インストーラーは未署名です（Authenticode `NotSigned`）。**Gatekeeper と SmartScreen は有効のままにしてください。** インストーラーを開く前に SHA-256 を計算し、リリースの `SHA256SUMS.txt` と `release-manifest.json` の値を確認します。[配布手順](docs/desktop-distribution.md)

## 既存ワークスペースの移行

移行は任意で、元のワークスペースを保持します。既存データを検出すると、**Settings → Files & history** で計画を確認し、承認してからインポートできます。SQLite バックアップにはコミット済み WAL データが含まれます。認証情報や秘密を無断でコピーせず、プロバイダーへ再接続し、移行した権限は明示的に承認します。

CLI では `athena-native migration` の `plan-workspace`、`import-workspace`、`verify-workspace` を使います。条件を満たすインポートは `rollback-workspace` で戻せます。[移行と復旧コマンド](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## リリース証拠と通知

- [インストール版の受け入れとベンチマーク](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [セキュリティとライセンスの確認](docs/release/v0.2.0-security-license-clearance.md)
- [macOS ARM64 CycloneDX SBOM](docs/release/sbom/athena-0.2.0-aarch64-apple-darwin.cdx.json) · [Windows x64 CycloneDX SBOM](docs/release/sbom/athena-0.2.0-x86_64-pc-windows-msvc.cdx.json)
- [第三者通知](THIRD_PARTY_NOTICES.md) · [Apache-2.0 ライセンス](LICENSE) · [プライバシーとデータ](PRIVACY.md)
