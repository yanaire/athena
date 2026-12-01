<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>Ein lokaler Arbeitsbereich für KI-gestützte Forschung.</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <strong>Deutsch</strong> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena vereint Modell-Chat, Research Bots, Projekte und Forschungsergebnisse in einer Desktop-Anwendung. Verfolgen Sie delegierte Aufgaben in **Team**, **Flow**, **Results** und **Tools** des Research Inspector, prüfen Sie die protokollierten Schritte und laden Sie Ergebnisse herunter. Modelle, Plugins, MCP-Verbindungen, Skills und Geräte lassen sich im Arbeitsbereich und in Settings verwalten. Bei einem externen Modell gehen die für die Inferenz erforderlichen Eingaben an dessen Anbieter.

## Demo im Browser

![Athena verarbeitet eine CSV- und eine Schaltungsdatei und zeigt den Arbeitsablauf sowie die gespeicherten Ergebnisse.](ui-evidence/recordings/athena-live-workflow.gif)

Aufgezeichnet mit dem laufenden Athena-Server unter Linux und der Oberfläche im Browser. Die Werkzeuge berechneten einen Mittelwert von **19 mV** und eine Zeitkonstante von **1 ms**. Der Browser lud die gespeicherte Statistik herunter. Das Modell lieferte gesteuerte Testantworten. [Browser-Abnahmetest](athena-backend-handoff/athena-codex-ui/qa/chat-browser-test.mjs)

## Schnellstart

Die **Entwicklervorschau für Athena v0.2.0** ist in Vorbereitung. v0.0.1 enthält Quellcode-Archive. Desktop-Installationsdateien und die unten genannten Vertriebskanäle stehen noch zur Veröffentlichung aus. [GitHub Releases](https://github.com/yanaire/athena/releases) · [Integrationsabnahme](docs/integration/unified-engineering-release-acceptance.md)

Der native Rust-Build für M7 lässt sich auf Apple Silicon und Windows x64 mit `npm run desktop:build:native` separat erstellen. Vor der Veröffentlichung müssen Anbieterfunktionen, die Migration des Arbeitsbereichs, die Installation und die Bedingungen für die Weitergabe geprüft werden. [M7-Status und Build](docs/native-engine/m7-cutover.md)

Für einen Test unter macOS oder Linux benötigen Sie Node.js 24.22.3, Python 3 und einen OpenAI-kompatiblen Server mit Streaming und Werkzeugaufrufen. Ersetzen Sie Adresse und Modell-ID durch die Werte Ihres Servers.

```sh
npm ci --ignore-scripts
python3 athena-backend-handoff/athena-codex-ui/build.py
ATHENA_ENDPOINT=http://127.0.0.1:8080/v1 ATHENA_MODEL=athena-local npm start
```

Öffnen Sie <http://127.0.0.1:4317>. Wählen Sie unter **Settings → Models & connections** ein Modell aus, prüfen Sie die Verbindung und speichern Sie das Profil. Öffnen oder erstellen Sie ein Projekt und beginnen Sie eine Forschungsunterhaltung. PowerShell-Befehle und weitere Anbieter finden Sie in der [Installationsanleitung](docs/installation.md) und im [Modellleitfaden](docs/model-providers.md).

## Desktop-Installation und unterstützte Plattformen

| Plattform | Build aus dem Quellcode | Geplanter Download |
| --- | --- | --- |
| macOS ab 13.5 · Apple Silicon | `npm run desktop:build` | DMG für Apple Silicon |
| Windows 10/11 x64 | `npm run desktop:build:windows` | NSIS `-setup.exe` |
| Linux | Browser-Host und Entwicklertests | Kein Desktop-Installer |

Erfüllen Sie die [Build-Voraussetzungen](docs/installation.md) und bauen Sie auf der Zielplattform. Kopieren Sie unter macOS das vollständige Bundle `Athena.app` nach „Programme“ und öffnen Sie es über Finder, Launchpad oder Spotlight. Unter Windows führen Sie den erzeugten NSIS-Installer aus und öffnen **Athena** über Start. Windows setzt .NET Framework 4.8 oder neuer und WebView2 voraus. Installation, Aktualisierung und Entfernung der öffentlichen Downloads müssen je Plattform geprüft werden.

| Vertriebskanal | Status |
| --- | --- |
| npm und Bun | Veröffentlichung von `@yanaire/athena` ausstehend. |
| Homebrew | Veröffentlichung des Casks `yanaire/tap/athena` ausstehend. |
| WinGet | Öffentliche Registrierung von `Yanaire.Athena` ausstehend. |
| GitHub Releases | v0.0.1 enthält Quellcode. Wählen Sie nach Veröffentlichung der Desktop-Version den Installer für Ihre Architektur und prüfen Sie dessen SHA-256. |

Der geplante Befehl `athena doctor` prüft die Plattform und den Installationsstatus. Bis zur Veröffentlichung helfen die [Build-Voraussetzungen](docs/installation.md) und die [bekannten Einschränkungen](docs/known-limitations.md).

### Erster Start, Sicherheit und Datenerhalt

- **macOS.** Kandidaten sind ad hoc signiert und haben keine Apple-Notarisierung. Prüfen Sie bei einem Gatekeeper-Hinweis die Herkunft und den SHA-256-Wert, bevor Sie der Anleitung von Apple folgen. [Apple Support](https://support.apple.com/de-de/102445)
- **Windows.** Der NSIS-Installer des Kandidaten ist unsigniert. SmartScreen oder Smart App Control kann warnen oder die Ausführung blockieren. Prüfen Sie die Herausgeberangaben und den veröffentlichten SHA-256-Wert. [Microsoft-Hilfe](https://support.microsoft.com/en-us/windows/security/windows-security/app-browser-control-in-the-windows-security-app)
- **Aktualisieren und deinstallieren.** Nutzen Sie den ursprünglichen Installationskanal. Ersetzen Sie bei einem Quellcode-Build die App unter macOS, oder verwenden Sie unter Windows den neuen NSIS-Installer und „Installierte Apps“. Sichern Sie vorher Ihren Arbeitsbereich. Pi nutzt standardmäßig `~/.athena/workspace`, konfigurierbar über `ATHENA_DATA_DIR`. Behalten Sie auch den separaten Native-Rust-Arbeitsbereich und eigene Projektordner, um Gespräche, Einstellungen und Ergebnisse zu erhalten. [Datenschutz und Daten](PRIVACY.md)

## Engineering-Plugins und Surfaces

Pi ist die Standard-Engine. Die optionale Native-Rust-Engine stellt das Engineering SDK und integrierte Surfaces bereit. Verwenden Sie laut [SDK-Anleitung](docs/engineering/README.md) `athena-native plugin`, um den Katalog einzusehen, eine festgelegte Version mit einem freigegebenen CPython 3.12 oder einem unterstützten lokalen Programm zu installieren und das Plugin im Projekt zu aktivieren. Prüfen und genehmigen Sie jede Ausführung. Die [Supportmatrix](docs/engineering/support.md) führt Linux-Tests, ausstehende macOS-Prüfungen und unter Windows als `unsupported` gekennzeichnete Pakete auf.

[Entwicklung](docs/development.md) · [Bekannte Einschränkungen](docs/known-limitations.md) · [Apache-2.0-Lizenz](LICENSE) · [Hinweise zu Drittanbietern](THIRD_PARTY_NOTICES.md) · [Offene Freigabepunkte](docs/oss-preview-status.md) · [Veröffentlichung vorbereiten](docs/desktop-distribution.md)
