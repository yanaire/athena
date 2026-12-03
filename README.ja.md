<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>手元で管理する AI 研究ワークスペース。</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <strong>日本語</strong> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena v0.3.0 **Native Rust Release Candidate / Developer Preview** は、Native Rust Engine を唯一のデスクトップ実行環境として使用します。デスクトップ版に Pi SDK や Node.js サイドカー（`athena-node`）は含まれません。

- **モデルとネットワーク。** OpenAI Chat Completions / Responses、Anthropic、Gemini、Azure、Ollama など15のアダプターに対応します。Credential Broker は OS のファイル権限で認証情報ファイルへのアクセスを制限します。マルチモーダル入力の画像処理はすべて Rust で行います。モデルプロバイダーと HTTP MCP はエンタープライズプロキシとカスタム CA 証明書に対応する共通ネットワークポリシーを使います。リモート推論の入力は選択したプロバイダーに送信されます。
- **研究ワークフロー。** Research Bots に数値ミッションを委任し、Team で進行状況を追い、Research Inspector で測定値と引用を確認できます。原稿エディターで下書きを開き、PDF.js で PDF をプレビューできます。
- **ツールとエンジニアリング。** MCP サーバーを stdio または Streamable HTTP で接続し、QuickJS と Python WASI Code Mode を実行して、Engineering Surfaces で結果を確認できます。[Engineering SDK](docs/engineering/README.md)

## v0.3.0 の新機能

- **Optimize。** 設定したモデルプロバイダーを使って、自律的に研究を繰り返します。これまでの測定値に応じて次の試行条件を調整し、Athena の再起動後は保存したチェックポイントから再開できます。
- **クロスプラットフォームのエンジニアリング。** 固定した実行ポリシーに基づくソルバーの診断結果を確認できます。対応環境では承認済みのソルバーを隔離して実行します。Windows x64 では外部ソルバーの隔離は引き続き `unsupported` です。[Engineering 対応表](docs/engineering/support.md)
- **科学データとビューアー。** プロジェクト内で大容量 CSV を閲覧できます。8 チャンネルの EMG/ECG/EEG/EDA 信号ビューアーは、最小値と最大値のピラミッドを使い、表示倍率を変えてもピークを保持します。3D NIfTI ビューアーは `.nii.gz` を読み込み、実際のボクセル間隔を反映します。表示モードは Single Slice、Slab MIP、4× Overview、Oblique MPR です。
- **文献とローカルのエビデンス。** TLS 証明書を厳密に検証して 7 つの文献サービスを検索し、PDF の該当箇所を根拠として引用できます。書誌情報は BibTeX または CSL-JSON で出力できます。プロジェクトごとの SQLite FTS5 インデックスを使い、検索結果を BM25 の関連度順に表示します。

Computer Use は v0.4.0 で扱う機能で、v0.3.0 では無効です。[PR #64](https://github.com/yanaire/athena/pull/64)

## Native デスクトップワークスペース

![合成 EMG 研究計画と記録された作業者・査読者の実行を表示する Native Research Inspector。](docs/integration/evidence/native-research-board.png)

パッケージ済みの Native デスクトップフロントエンドを Chromium で動かし、制御された Tauri 応答で合成 EMG 研究の記録を表示した画面です。Research Inspector では研究計画、測定値、検証状況を確認できます。原稿エディターには引用した根拠とレビュー結果が表示され、PDF.js で生成済みの原稿 PDF を確認できます。[原稿エディターのキャプチャ](docs/integration/evidence/native-manuscript-editor.png) · [キャプチャの証拠](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [インストール版の受け入れとベンチマーク（v0.2.0）](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [セキュリティとライセンスの確認（v0.2.0）](docs/release/v0.2.0-security-license-clearance.md)

## クイックスタート

### オプション A — インストールと更新

v0.3.0 の GitHub Releases での一般公開は保留中です。公開には、Apple Silicon 搭載 Mac と Windows 11 x64 搭載 PC の実機での GUI 受け入れ試験、実際のモデルと API の動作確認、最終セキュリティレビューの承認が必要です。公開後は Apple Silicon 用 DMG または Windows x64 用 NSIS インストーラー（`-setup.exe`）を選んでください。[GitHub Releases](https://github.com/yanaire/athena/releases)

v0.2.0 または v0.2.1 から更新しても、ローカルの SQLite ワークスペース（`PRAGMA user_version = 1`）は引き継がれます。新しい科学データセットとプロジェクトごとのエビデンス索引は、ワークスペースのデータベースと並べて別ファイルに保存します。

npm/Bun、Homebrew、WinGet での配布も公開待ちです。[配布手順](docs/desktop-distribution.md)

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

| プラットフォーム | v0.3.0 リリース候補のデスクトップ配布対象 |
| --- | --- |
| macOS 13.5 以降 · Apple Silicon（ARM64） | DMG 対象。`npm run desktop:build` で `Athena.app` を作り、その後ローカル DMG を作成します。Intel Mac（x86_64）は非対応です。 |
| Windows 10/11 x64 | NSIS `-setup.exe` 対象。`npm run desktop:build:windows` でビルドします。`.NET Framework 4.8` 以降と WebView2 が必要です。 |
| Linux | Native CLI、Rust ワークスペーステスト、ブラウザー UI QA 用の開発環境。v0.3.0 のデスクトップインストーラーはありません。 |

### 初回起動とインストーラーの確認

このリリース候補では macOS の Developer ID 署名と Apple の公証、Windows の Authenticode 署名はいずれも未確認です。**Gatekeeper と SmartScreen は有効のままにしてください。** 公開後は、インストーラーを開く前に SHA-256 を計算し、`SHA256SUMS.txt` と `release-manifest.json` の両方の値と照合してください。[配布手順](docs/desktop-distribution.md)

## 既存ワークスペースの移行

移行は任意で、元のワークスペースを保持します。既存データを検出すると、**Settings → Files & history** で計画を確認し、承認してからインポートできます。SQLite バックアップにはコミット済み WAL データが含まれます。認証情報や秘密を無断でコピーせず、プロバイダーへ再接続し、移行した権限は明示的に承認します。

CLI では `athena-native migration` の `plan-workspace`、`import-workspace`、`verify-workspace` を使います。条件を満たすインポートは `rollback-workspace` で戻せます。[移行と復旧コマンド](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## リリース証拠と通知

- [v0.3.0 リリース候補](docs/release/v0.3.0-release-candidate.md) · [実機受け入れ試験のチェックリスト](docs/release/phase3-real-device-acceptance.md)
- [macOS ARM64 CycloneDX SBOM](docs/release/sbom/athena-0.3.0-aarch64-apple-darwin.cdx.json) · [Windows x64 CycloneDX SBOM](docs/release/sbom/athena-0.3.0-x86_64-pc-windows-msvc.cdx.json)
- v0.2.0 · [インストール版の受け入れとベンチマーク](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [セキュリティとライセンスの確認](docs/release/v0.2.0-security-license-clearance.md) · [OSS プレビューの状況](docs/oss-preview-status.md)
- [第三者通知](THIRD_PARTY_NOTICES.md) · [Apache-2.0 ライセンス](LICENSE) · [プライバシーとデータ](PRIVACY.md)
