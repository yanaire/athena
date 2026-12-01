<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>Ein lokaler Arbeitsbereich für KI-gestützte Forschung.</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <strong>Deutsch</strong> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

**Athena v0.2.0 — Native Rust Developer Preview** verwendet standardmäßig die native Rust-Engine als einzige Desktop-Laufzeit. Das Desktop-Paket enthält weder Pi SDK noch den Node.js-Sidecar `athena-node`.

Node.js wird außerdem für Entwicklungswerkzeuge und den eigenständigen Launcher verwendet. Es ist kein Runtime-Prozess des Desktop-Produkts.

- **Modelle und Netzwerk.** 15 Provideradapter, darunter OpenAI Chat Completions und Responses, Anthropic, Gemini, Azure und Ollama. Der Credential Broker schützt Zugangsdaten mit den Berechtigungen des Betriebssystems. Multimodale Bildeingaben werden vollständig in Rust verarbeitet. Provider und HTTP-MCP verwenden dieselbe Netzwerkpolicy für Unternehmens-Proxys und eigene CA-Zertifikate. Bei Remote-Inferenz werden Eingaben an den ausgewählten Anbieter gesendet.
- **Forschungsablauf.** Übertragen Sie numerische Missionen an Research Bots, verfolgen Sie die Arbeit in Team und prüfen Sie Messungen und Zitate im Research Inspector. Manuskriptentwürfe öffnen Sie im Editor, PDFs in der integrierten PDF.js-Vorschau.
- **Werkzeuge und Engineering.** Verbinden Sie MCP-Server über stdio oder Streamable HTTP, führen Sie QuickJS und Python im WASI Code Mode aus und prüfen Sie Engineering-Ergebnisse in Engineering Surfaces. [Engineering SDK](docs/engineering/README.md)

## Nativer Desktop-Arbeitsbereich

![Der Research Inspector zeigt den Forschungsplan und protokollierte Worker- und Reviewer-Durchläufe einer synthetischen EMG-Studie.](docs/integration/evidence/native-research-board.png)

Die Aufnahme zeigt das verpackte Native-Desktop-Frontend in Chromium mit kontrollierten Tauri-Antworten und synthetischen EMG-Daten. Im Research Inspector sehen Sie Plan, Messungen und deren Prüfstatus. Der Manuskript-Editor zeigt zitierte Belege und die Prüfentscheidung. PDF.js zeigt das erstellte Manuskript. [Aufnahme des Manuskript-Editors](docs/integration/evidence/native-manuscript-editor.png) · [Belege zu den Aufnahmen](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [Akzeptanz und Benchmarks der installierten Anwendung](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Sicherheits- und Lizenzprüfung](docs/release/v0.2.0-security-license-clearance.md)

## Schnellstart

### Option A — Release-Installer oder Launcher

Die öffentliche Veröffentlichung der Developer Preview **v0.2.0 steht noch aus**. Nach der Veröffentlichung finden Sie auf GitHub Releases das DMG für Apple Silicon oder den NSIS-Installer `-setup.exe` für Windows x64. Die alte Version `v0.0.1` enthält ausschließlich Quellarchive. [GitHub Releases](https://github.com/yanaire/athena/releases)

Launcher und Paketmetadaten liegen vorbereitet im Repository. npm, Homebrew und WinGet benötigen noch die Veröffentlichung in externen Registrierungen. [Distributionsvorbereitung](docs/desktop-distribution.md)

| Kanal | Befehl nach Veröffentlichung |
| --- | --- |
| npm oder Bun | `npx @yanaire/athena` oder `bunx @yanaire/athena`. Hängen Sie für die Developer Preview `@preview` an den Paketnamen an. |
| Homebrew | `brew install --cask yanaire/tap/athena` |
| WinGet | `winget install Yanaire.Athena` |

### Option B — Aus dem Quellcode bauen

Auf dem Zielsystem benötigen Sie Node.js 24+, Python 3, Rust und die Plattformwerkzeuge. Auf macOS sind Xcode Command Line Tools erforderlich. Unter Windows benötigen Sie Visual Studio C++ Build Tools und das Windows SDK.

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

Der Build auf macOS erzeugt `Athena.app`. Der folgende Prüfschritt erstellt und überprüft ein lokales DMG.

Öffnen Sie Athena und konfigurieren und prüfen Sie in **Settings → Models & connections** ein Modell für Ihren Arbeitsbereich.

## Plattformunterstützung

| Plattform | Desktop-Verteilung in v0.2.0 |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | DMG-Ziel. `Athena.app` mit `npm run desktop:build` erstellen und das lokale DMG anschließend prüfen. Intel-Macs (x86_64) werden nicht unterstützt. |
| Windows 10/11 x64 | NSIS-Ziel `-setup.exe`. Build mit `npm run desktop:build:windows`. Erfordert .NET Framework 4.8+ und WebView2. |
| Linux | Entwicklungsplattform für Native CLI, Rust-Workspace-Tests und Browser-UI-QA. Kein Desktop-Installer in v0.2.0. |

Unter Windows meldet die verwaltete Subprozess-Isolation für externe Engineering-SDK-Solver `unsupported`. [Engineering-Supportmatrix](docs/engineering/support.md)

### Erster Start und Installer-Prüfung

Die macOS Developer Preview ist ad hoc signiert und nicht von Apple notarisiert. Der Windows-NSIS-Installer ist unsigniert (Authenticode `NotSigned`). Lassen Sie Gatekeeper und SmartScreen aktiviert. Prüfen Sie vor dem Öffnen den SHA-256-Wert gegen `SHA256SUMS.txt` und `release-manifest.json` des Releases. [Distributionsvorbereitung](docs/desktop-distribution.md)

## Älteren Arbeitsbereich migrieren

Die Migration ist optional und lässt den alten Arbeitsbereich unverändert. Erkennt Athena ältere Daten, bietet **Settings → Files & history** einen Plan, den Sie vor dem Import prüfen und bestätigen. SQLite-Sicherungen schließen bestätigte WAL-Daten ein. Zugangsdaten und Geheimnisse werden nie stillschweigend kopiert. Verbinden Sie Anbieter erneut und bestätigen Sie migrierte Berechtigungen, wenn Sie dazu aufgefordert werden.

Verwenden Sie in der CLI `athena-native migration` mit `plan-workspace`, `import-workspace`, `verify-workspace` und für geeignete Importe `rollback-workspace`. [Migrationsbefehle und Wiederherstellung](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## Release-Nachweise und Hinweise

- [Akzeptanz und Benchmarks der installierten Anwendung](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Sicherheits- und Lizenzprüfung](docs/release/v0.2.0-security-license-clearance.md) · [Offene Release-Gates](docs/oss-preview-status.md)
- [CycloneDX-SBOM für macOS ARM64](docs/release/sbom/athena-0.2.0-aarch64-apple-darwin.cdx.json) · [CycloneDX-SBOM für Windows x64](docs/release/sbom/athena-0.2.0-x86_64-pc-windows-msvc.cdx.json)
- [Drittanbieterhinweise](THIRD_PARTY_NOTICES.md) · [Apache-2.0-Lizenz](LICENSE) · [Datenschutz und Daten](PRIVACY.md)
