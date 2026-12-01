<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>Un espace de travail local pour la recherche assistée par l’IA.</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <strong>Français</strong> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena réunit les échanges avec les modèles, les Research Bots, les projets et les résultats dans une application de bureau. Les onglets **Team**, **Flow**, **Results** et **Tools** du Research Inspector permettent de suivre les tâches déléguées, de consulter leur exécution et de télécharger les résultats. Les modèles, extensions, connexions MCP, compétences et appareils se gèrent dans l’espace de travail et dans Settings. Avec un modèle distant, les données nécessaires à l’inférence sont envoyées à son fournisseur.

## Démonstration dans le navigateur

![Athena traite un fichier CSV et un fichier de circuit, puis affiche le déroulement du travail et les résultats enregistrés.](ui-evidence/recordings/athena-live-workflow.gif)

Capture du serveur Athena en fonctionnement sous Linux, avec l’interface ouverte dans un navigateur. Les outils ont calculé une moyenne de **19 mV** et une constante de temps de **1 ms**. Le navigateur a téléchargé les statistiques enregistrées. Le modèle a fourni des réponses de test pour cette capture. [Test de validation dans le navigateur](athena-backend-handoff/athena-codex-ui/qa/chat-browser-test.mjs)

## Démarrage rapide

La **version de prévisualisation Athena v0.2.0 destinée aux développeurs** est en préparation. La version v0.0.1 contient des archives de code source. Les installeurs de bureau et les canaux de distribution ci-dessous sont en attente de publication. [GitHub Releases](https://github.com/yanaire/athena/releases) · [Compte rendu de validation](docs/integration/unified-engineering-release-acceptance.md)

La version candidate M7 en Rust natif se compile séparément sur Apple Silicon et Windows x64 avec `npm run desktop:build:native`. La publication exige de vérifier les fournisseurs, la migration de l’espace de travail, l’installation et les conditions de redistribution. [État et compilation de M7](docs/native-engine/m7-cutover.md)

Pour essayer cette version sous macOS ou Linux, utilisez Node.js 24.22.3, Python 3 et un serveur compatible OpenAI qui accepte les réponses en streaming et les appels d’outils. Remplacez l’adresse et l’identifiant du modèle par ceux de votre serveur.

```sh
npm ci --ignore-scripts
python3 athena-backend-handoff/athena-codex-ui/build.py
ATHENA_ENDPOINT=http://127.0.0.1:8080/v1 ATHENA_MODEL=athena-local npm start
```

Ouvrez <http://127.0.0.1:4317>. Dans **Settings → Models & connections**, choisissez un modèle, vérifiez la connexion et enregistrez le profil. Ouvrez ou créez un projet pour démarrer une conversation de recherche. Les commandes PowerShell et les autres fournisseurs sont décrits dans le [guide d’installation depuis les sources](docs/installation.md) et le [guide des modèles](docs/model-providers.md).

## Installation de bureau et plateformes prises en charge

| Plateforme | Compilation depuis les sources | Fichier prévu |
| --- | --- | --- |
| macOS 13.5 ou ultérieur · Apple Silicon | `npm run desktop:build` | DMG pour Apple Silicon |
| Windows 10/11 x64 | `npm run desktop:build:windows` | NSIS `-setup.exe` |
| Linux | Serveur pour navigateur et tests de développement | Pas d’installeur de bureau |

Installez les [prérequis](docs/installation.md) et compilez sur une machine de la plateforme cible. Sous macOS, copiez `Athena.app` dans Applications, puis ouvrez-la depuis Finder, Launchpad ou Spotlight. Sous Windows, exécutez l’installeur NSIS généré, puis ouvrez **Athena** depuis Démarrer. Windows exige .NET Framework 4.8 ou ultérieur et WebView2. L’installation, la mise à jour et la désinstallation des téléchargements publics restent à valider sur chaque plateforme.

| Canal | État actuel |
| --- | --- |
| npm et Bun | Publication de `@yanaire/athena` en attente. |
| Homebrew | Publication du cask `yanaire/tap/athena` en attente. |
| WinGet | Enregistrement public de `Yanaire.Athena` en attente. |
| GitHub Releases | v0.0.1 fournit les sources. À la sortie de la version de bureau, choisissez l’installeur de votre architecture et vérifiez son SHA-256. |

La commande prévue `athena doctor` vérifiera la compatibilité de la plateforme et l’état de l’installation. En attendant, consultez les [prérequis](docs/installation.md) et les [limites connues](docs/known-limitations.md).

### Premier lancement, sécurité et conservation des données

- **macOS.** Les versions candidates portent une signature ad hoc et ne sont pas notariées par Apple. Si Gatekeeper affiche un avertissement, vérifiez la provenance et le SHA-256, puis suivez les indications d’Apple. [Assistance Apple](https://support.apple.com/fr-fr/102445)
- **Windows.** L’installeur NSIS candidat est non signé. SmartScreen ou Smart App Control peut afficher un avertissement ou bloquer l’installation. Vérifiez les informations de l’éditeur et le SHA-256 publié. [Aide Microsoft](https://support.microsoft.com/en-us/windows/security/windows-security/app-browser-control-in-the-windows-security-app)
- **Mise à jour et désinstallation.** Utilisez le canal d’installation d’origine. Pour une compilation locale, remplacez l’application sous macOS, ou utilisez le nouvel installeur NSIS et **Applications installées** sous Windows. Sauvegardez d’abord vos données. Pi utilise par défaut `~/.athena/workspace`, modifiable via `ATHENA_DATA_DIR`. Conservez aussi l’espace séparé de Native Rust et les dossiers de projets pour préserver conversations, réglages et résultats. [Confidentialité et données](PRIVACY.md)

## Extensions d’ingénierie et Surfaces

Pi est le moteur par défaut. Le moteur Native Rust, facultatif, donne accès à l’Engineering SDK et aux Surfaces intégrées. Suivez le [guide du SDK](docs/engineering/README.md) et utilisez `athena-native plugin` pour consulter le catalogue, installer une version précise avec un interpréteur CPython 3.12 approuvé ou un exécutable local compatible, puis l’activer dans le projet. Vérifiez et approuvez chaque demande d’exécution. La [matrice de prise en charge](docs/engineering/support.md) présente les essais réalisés sous Linux, la validation macOS en attente et les extensions signalées comme `unsupported` sous Windows.

[Développement](docs/development.md) · [Limites connues](docs/known-limitations.md) · [Licence Apache-2.0](LICENSE) · [Mentions de tiers](THIRD_PARTY_NOTICES.md) · [Conditions de publication](docs/oss-preview-status.md) · [Préparation de la distribution](docs/desktop-distribution.md)
