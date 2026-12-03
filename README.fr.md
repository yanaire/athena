<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>Un espace de travail local pour la recherche assistée par l’IA.</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <strong>Français</strong> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

**Athena v0.3.0 — Native Rust Release Candidate / Developer Preview** utilise le moteur Rust natif comme seul environnement d’exécution de l’application de bureau. Celle-ci n’embarque ni le Pi SDK ni le processus auxiliaire Node.js `athena-node`.

Node.js sert également aux outils de développement et au launcher autonome. Il ne s’exécute pas comme processus de l’application de bureau.

- **Modèles et réseau.** 15 adaptateurs de fournisseurs, dont OpenAI Chat Completions et Responses, Anthropic, Gemini, Azure et Ollama. Le Credential Broker protège les identifiants grâce aux autorisations du système d’exploitation. Le traitement des entrées d’images multimodales repose entièrement sur Rust. Les fournisseurs et MCP sur HTTP partagent une politique réseau pour les proxys d’entreprise et les certificats CA personnalisés. L’inférence distante transmet les données nécessaires au fournisseur sélectionné.
- **Recherche.** Déléguez des missions numériques à Research Bots, suivez leur travail dans Team et consultez mesures et citations dans Research Inspector. Ouvrez les brouillons dans l’éditeur de manuscrits et les PDF dans l’aperçu PDF.js intégré.
- **Outils et ingénierie.** Connectez les serveurs MCP par stdio ou Streamable HTTP, exécutez QuickJS et Python en WASI Code Mode et consultez les résultats d’ingénierie dans Engineering Surfaces. [Engineering SDK](docs/engineering/README.md)

## Nouveautés de la v0.3.0

- **Optimize.** Lancez une boucle de recherche autonome avec le fournisseur de modèles configuré. L’optimisation adaptative s’appuie sur les mesures précédentes pour choisir les paramètres de l’essai suivant. Les points de reprise enregistrés permettent de poursuivre la recherche après un redémarrage d’Athena.
- **Ingénierie multiplateforme.** Chaque diagnostic de solveur est associé à une version précise de la politique d’exécution. Sur les plateformes prises en charge, les solveurs autorisés s’exécutent de manière isolée. Sous Windows x64, l’isolation des solveurs externes conserve le statut `unsupported`. [Matrice de prise en charge Engineering](docs/engineering/support.md)
- **Données scientifiques et visualisation.** Parcourez de grands fichiers CSV au sein du projet. Le visualiseur de signaux EMG/ECG/EEG/EDA à 8 canaux utilise une pyramide de minima et de maxima pour préserver les pics à chaque niveau de zoom. Le visualiseur NIfTI 3D lit les fichiers `.nii.gz`, respecte l’espacement physique des voxels et propose les vues Single Slice, Slab MIP, 4× Overview et Oblique MPR.
- **Bibliographie et sources locales.** Le client bibliographique interroge sept fournisseurs avec une vérification stricte des certificats TLS. Vous pouvez citer un passage précis d’un PDF et exporter les références en BibTeX ou CSL-JSON. Chaque projet dispose de son propre index SQLite FTS5, qui classe les résultats par pertinence avec BM25.

Computer Use est prévu pour la v0.4.0 et reste désactivé dans la v0.3.0. [PR #64](https://github.com/yanaire/athena/pull/64)

## Espace de travail de bureau natif

![Research Inspector présente le plan de recherche EMG synthétique et les tentatives consignées des exécutants et du réviseur.](docs/integration/evidence/native-research-board.png)

La capture montre le frontend Native empaqueté pour le bureau dans Chromium, avec des réponses Tauri contrôlées et les données d’une étude EMG synthétique. Research Inspector présente le plan, les mesures et leur statut de vérification. L’éditeur de manuscrit affiche les éléments cités et la décision de révision. PDF.js prévisualise le manuscrit compilé. [Capture de l’éditeur de manuscrit](docs/integration/evidence/native-manuscript-editor.png) · [Éléments associés aux captures](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [Acceptation et benchmarks de l’application installée (v0.2.0)](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Sécurité et licences (v0.2.0)](docs/release/v0.2.0-security-license-clearance.md)

## Démarrage rapide

### Option A — Installation et mise à jour

La publication de la v0.3.0 sur GitHub Releases reste en attente. Elle nécessite la validation de l’interface graphique sur des Mac physiques équipés d’Apple Silicon et des PC physiques sous Windows 11 x64, des essais en conditions réelles avec les modèles et les API, ainsi que l’approbation finale de sécurité. Après publication, choisissez le DMG pour Apple Silicon ou l’installeur NSIS (`-setup.exe`) pour Windows x64. [GitHub Releases](https://github.com/yanaire/athena/releases)

La mise à jour depuis la v0.2.0 ou la v0.2.1 conserve votre espace de travail SQLite local (`PRAGMA user_version = 1`). Les nouveaux jeux de données scientifiques et l’index des sources du projet sont stockés dans des fichiers distincts à côté de la base de données de l’espace de travail.

La distribution via npm/Bun, Homebrew et WinGet reste également en attente. [Préparation de la distribution](docs/desktop-distribution.md)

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

| Plateforme | Distribution de bureau prévue pour la version candidate v0.3.0 |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | Cible DMG. Créez `Athena.app` avec `npm run desktop:build`, puis créez/vérifiez le DMG local. Les Mac Intel (x86_64) ne sont pas pris en charge. |
| Windows 10/11 x64 | Cible NSIS `-setup.exe`. Compilation avec `npm run desktop:build:windows`. .NET Framework 4.8+ et WebView2 requis. |
| Linux | Plateforme de développement pour la Native CLI, les tests Rust et la QA de l’interface dans le navigateur. Aucun installeur de bureau en v0.3.0. |

### Premier lancement et vérification de l’installeur

La signature Developer ID et la notarisation Apple sous macOS, ainsi que la signature Authenticode sous Windows, restent à vérifier pour cette version candidate. Gardez **Gatekeeper et SmartScreen activés**. Une fois l’installeur publié, comparez son empreinte SHA-256 aux valeurs de `SHA256SUMS.txt` et de `release-manifest.json` avant de l’ouvrir. [Préparation de la distribution](docs/desktop-distribution.md)

## Migrer un ancien espace de travail

La migration est facultative et laisse intact l’ancien espace de travail. Si Athena détecte des données antérieures, **Settings → Files & history** propose un plan à examiner et à approuver avant l’import. Les sauvegardes SQLite incluent les données validées du WAL. Les identifiants et secrets ne sont jamais copiés silencieusement. Reconnectez les fournisseurs et approuvez explicitement les autorisations migrées si Athena le demande.

Dans la CLI, utilisez `athena-native migration` avec `plan-workspace`, `import-workspace`, `verify-workspace` et, pour les imports admissibles, `rollback-workspace`. [Commandes de migration et récupération](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## Éléments de preuve et mentions de la version

- [Version candidate v0.3.0](docs/release/v0.3.0-release-candidate.md) · [Vérifications sur machines physiques](docs/release/phase3-real-device-acceptance.md)
- [SBOM CycloneDX macOS ARM64](docs/release/sbom/athena-0.3.0-aarch64-apple-darwin.cdx.json) · [SBOM CycloneDX Windows x64](docs/release/sbom/athena-0.3.0-x86_64-pc-windows-msvc.cdx.json)
- v0.2.0 · [Acceptation et benchmarks de l’application installée](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Sécurité et licences](docs/release/v0.2.0-security-license-clearance.md) · [État de la préversion open source](docs/oss-preview-status.md)
- [Mentions de tiers](THIRD_PARTY_NOTICES.md) · [Licence Apache-2.0](LICENSE) · [Confidentialité et données](PRIVACY.md)
