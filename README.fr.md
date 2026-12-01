<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>Un espace de travail local pour la recherche assistée par l’IA.</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <strong>Français</strong> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

**Athena v0.2.0 — Native Rust Developer Preview** utilise par défaut le moteur Rust natif comme seule version d’exécution du bureau. L’application de bureau n’embarque ni Pi SDK ni le processus Node.js `athena-node`.

Node.js sert également aux outils de développement et au launcher autonome. Il ne s’exécute pas comme processus de l’application de bureau.

- **Modèles et réseau.** 15 adaptateurs de fournisseurs, dont OpenAI Chat Completions et Responses, Anthropic, Gemini, Azure et Ollama. Le Credential Broker protège les identifiants grâce aux autorisations du système d’exploitation. Le traitement des entrées d’images multimodales repose entièrement sur Rust. Les fournisseurs et MCP sur HTTP partagent une politique réseau pour les proxys d’entreprise et les certificats CA personnalisés. L’inférence distante transmet les données nécessaires au fournisseur sélectionné.
- **Recherche.** Déléguez des missions numériques à Research Bots, suivez leur travail dans Team et consultez mesures et citations dans Research Inspector. Ouvrez les brouillons dans l’éditeur de manuscrits et les PDF dans l’aperçu PDF.js intégré.
- **Outils et ingénierie.** Connectez les serveurs MCP par stdio ou Streamable HTTP, exécutez QuickJS et Python en WASI Code Mode et consultez les résultats d’ingénierie dans Engineering Surfaces. [Engineering SDK](docs/engineering/README.md)

## Espace de travail de bureau natif

![Research Inspector présente le plan de recherche EMG synthétique et les tentatives consignées des exécutants et du réviseur.](docs/integration/evidence/native-research-board.png)

La capture montre le frontend Native empaqueté pour le bureau dans Chromium, avec des réponses Tauri contrôlées et les données d’une étude EMG synthétique. Research Inspector présente le plan, les mesures et leur statut de vérification. L’éditeur de manuscrit affiche les éléments cités et la décision de révision. PDF.js prévisualise le manuscrit compilé. [Capture de l’éditeur de manuscrit](docs/integration/evidence/native-manuscript-editor.png) · [Éléments associés aux captures](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [Acceptation et benchmarks de l’application installée](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Sécurité et licences](docs/release/v0.2.0-security-license-clearance.md)

## Démarrage rapide

### Option A — Installeur ou launcher de la version publiée

La publication publique de la Developer Preview **v0.2.0 est en attente**. Une fois publiée, choisissez sur GitHub Releases le DMG Apple Silicon ou l’installeur NSIS `-setup.exe` pour Windows x64. L’ancienne version `v0.0.1` ne contient que des archives des sources. [GitHub Releases](https://github.com/yanaire/athena/releases)

Le launcher et les métadonnées de paquet sont préparés dans le dépôt. Leur publication sur les registres externes reste nécessaire pour npm, Homebrew et WinGet. [Préparation de la distribution](docs/desktop-distribution.md)

| Canal | Commande après publication |
| --- | --- |
| npm ou Bun | `npx @yanaire/athena` ou `bunx @yanaire/athena`. Ajoutez `@preview` au nom du paquet pour la Developer Preview. |
| Homebrew | `brew install --cask yanaire/tap/athena` |
| WinGet | `winget install Yanaire.Athena` |

### Option B — Compilation depuis les sources

Compilez sur la plateforme cible avec Node.js 24+, Python 3, Rust et les outils de compilation de la plateforme. Sur macOS, Xcode Command Line Tools sont nécessaires. Sous Windows, il faut Visual Studio C++ Build Tools et le Windows SDK.

```sh
# macOS Apple Silicon
npm ci --ignore-scripts && npm run desktop:build
node scripts/check-macos-dmg.mjs

# Windows x64
npm ci --ignore-scripts
npm run desktop:build:windows

# Native CLI
cargo run -p athena-cli -- --help
```

La compilation macOS produit `Athena.app`. L’étape suivante crée et vérifie un DMG local.

Ouvrez Athena, puis configurez et vérifiez un modèle pour votre espace de travail dans **Settings → Models & connections**.

## Plateformes prises en charge

| Plateforme | Distribution de bureau v0.2.0 |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | Cible DMG. Créez `Athena.app` avec `npm run desktop:build`, puis créez/vérifiez le DMG local. Les Mac Intel (x86_64) ne sont pas pris en charge. |
| Windows 10/11 x64 | Cible NSIS `-setup.exe`. Compilation avec `npm run desktop:build:windows`. .NET Framework 4.8+ et WebView2 requis. |
| Linux | Plateforme de développement pour la Native CLI, les tests Rust et la QA de l’interface dans le navigateur. Aucun installeur de bureau en v0.2.0. |

Sous Windows, l’isolation gérée des sous-processus pour les solveurs externes de l’Engineering SDK signale `unsupported`. [Matrice de prise en charge Engineering](docs/engineering/support.md)

### Premier lancement et vérification de l’installeur

La Developer Preview macOS utilise une signature ad hoc et n’est pas notariée par Apple. L’installeur NSIS Windows n’est pas signé (Authenticode `NotSigned`). Gardez Gatekeeper et SmartScreen activés. Avant d’ouvrir un installeur, comparez son SHA-256 à ceux de `SHA256SUMS.txt` et `release-manifest.json` de la version. [Préparation de la distribution](docs/desktop-distribution.md)

## Migrer un ancien espace de travail

La migration est facultative et laisse intact l’ancien espace de travail. Si Athena détecte des données antérieures, **Settings → Files & history** propose un plan à examiner et à approuver avant l’import. Les sauvegardes SQLite incluent les données validées du WAL. Les identifiants et secrets ne sont jamais copiés silencieusement. Reconnectez les fournisseurs et approuvez explicitement les autorisations migrées si Athena le demande.

Dans la CLI, utilisez `athena-native migration` avec `plan-workspace`, `import-workspace`, `verify-workspace` et, pour les imports admissibles, `rollback-workspace`. [Commandes de migration et récupération](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## Éléments de preuve et mentions de la version

- [Acceptation et benchmarks de l’application installée](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Sécurité et licences](docs/release/v0.2.0-security-license-clearance.md) · [Points restants avant publication](docs/oss-preview-status.md)
- [SBOM CycloneDX macOS ARM64](docs/release/sbom/athena-0.2.0-aarch64-apple-darwin.cdx.json) · [SBOM CycloneDX Windows x64](docs/release/sbom/athena-0.2.0-x86_64-pc-windows-msvc.cdx.json)
- [Mentions de tiers](THIRD_PARTY_NOTICES.md) · [Licence Apache-2.0](LICENSE) · [Confidentialité et données](PRIVACY.md)
