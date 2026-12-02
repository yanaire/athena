<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>Un espacio de trabajo local para la investigación asistida por IA.</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <strong>Español</strong> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

**Athena v0.2.0 — Native Rust Developer Preview** usa por defecto el motor Rust nativo como única implementación de escritorio. La aplicación no incluye Pi SDK ni el proceso Node.js `athena-node`.

Node.js también se usa en herramientas de desarrollo y en el launcher independiente. No es un proceso de runtime del producto de escritorio.

- **Modelos y red.** Conecta con 15 adaptadores de proveedores, entre ellos OpenAI Chat Completions y Responses, Anthropic, Gemini, Azure y Ollama. Credential Broker protege las credenciales con los permisos del sistema operativo. La entrada de imágenes multimodales se procesa íntegramente en Rust. Los proveedores y MCP por HTTP comparten una política de red para proxies empresariales y certificados CA personalizados. La inferencia remota envía los datos necesarios al proveedor seleccionado.
- **Flujo de investigación.** Delega misiones numéricas en Research Bots, sigue el trabajo en Team y revisa mediciones y citas en Research Inspector. Abre borradores en el editor de manuscritos y PDF en la vista integrada de PDF.js.
- **Herramientas e ingeniería.** Conecta servidores MCP mediante stdio o Streamable HTTP, ejecuta QuickJS y Python en Code Mode con WASI y consulta resultados de ingeniería en Engineering Surfaces. [Engineering SDK](docs/engineering/README.md)

## Espacio de trabajo de escritorio Native

![Research Inspector muestra el plan de investigación EMG sintético y los intentos registrados del equipo y del revisor.](docs/integration/evidence/native-research-board.png)

La captura muestra el frontend Native empaquetado para escritorio en Chromium, con respuestas Tauri controladas y registros de un estudio EMG sintético. En Research Inspector se pueden consultar el plan, las mediciones y su estado de verificación. El editor de manuscritos muestra las evidencias citadas y la decisión de revisión, y PDF.js previsualiza el manuscrito compilado. [Captura del editor de manuscritos](docs/integration/evidence/native-manuscript-editor.png) · [Evidencia de las capturas](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [Aceptación y benchmarks de la aplicación instalada](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Revisión de seguridad y licencias](docs/release/v0.2.0-security-license-clearance.md)

## Inicio rápido

### Opción A — Instalador o launcher de la versión

La publicación pública de la Developer Preview **v0.2.0 está pendiente**. Cuando se publique, elige el DMG para Apple Silicon o el instalador NSIS `-setup.exe` para Windows x64 en GitHub Releases. La versión anterior `v0.0.1` contiene solo archivos de código fuente. [GitHub Releases](https://github.com/yanaire/athena/releases)

El launcher y los metadatos de empaquetado están preparados en el repositorio. Aún falta publicarlos en registros externos para habilitar npm, Homebrew y WinGet. [Preparación de la distribución](docs/desktop-distribution.md)

| Canal | Comando tras su publicación |
| --- | --- |
| npm o Bun | `npx @yanaire/athena` o `bunx @yanaire/athena`. Añade `@preview` al nombre del paquete para usar la Developer Preview. |
| Homebrew | `brew install --cask yanaire/tap/athena` |
| WinGet | `winget install Yanaire.Athena` |

### Opción B — Compilar desde el código fuente

Compila en la plataforma de destino con Node.js 24+, Python 3, Rust y las herramientas correspondientes. En macOS hacen falta Xcode Command Line Tools. En Windows se requieren Visual Studio C++ Build Tools y Windows SDK.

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

La compilación para macOS genera `Athena.app`. El siguiente paso crea y verifica un DMG local.

Abre Athena y, en **Settings → Models & connections**, configura y verifica un modelo para tu espacio de trabajo.

## Plataformas compatibles

| Plataforma | Distribución de escritorio v0.2.0 |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | DMG previsto. Genera `Athena.app` con `npm run desktop:build` y luego crea/verifica el DMG local. Los Mac Intel (x86_64) no son compatibles. |
| Windows 10/11 x64 | Instalador NSIS `-setup.exe` previsto. Compila con `npm run desktop:build:windows`. Requiere .NET Framework 4.8+ y WebView2. |
| Linux | Plataforma de desarrollo para Native CLI, pruebas del espacio Rust y QA de la interfaz en navegador. Sin instalador de escritorio en v0.2.0. |

En Windows, el aislamiento administrado de subprocesos para solucionadores externos del Engineering SDK informa `unsupported`. [Matriz de soporte de Engineering](docs/engineering/support.md)

### Primer inicio y verificación del instalador

La versión preliminar de macOS usa firma ad hoc y no está notarizada por Apple. El instalador NSIS de Windows no está firmado (Authenticode `NotSigned`). Mantén activos Gatekeeper y SmartScreen. Antes de abrir un instalador, compara su SHA-256 con `SHA256SUMS.txt` y `release-manifest.json` de la publicación. [Preparación de la distribución](docs/desktop-distribution.md)

## Migrar un espacio de trabajo anterior

La migración es opcional y conserva intacto el espacio de trabajo anterior. Cuando Athena detecta datos heredados, **Settings → Files & history** ofrece un plan para revisar y aprobar antes de importar. Los respaldos SQLite incluyen los datos confirmados en WAL. Las credenciales y los secretos nunca se copian sin aviso. Si se solicita, vuelve a conectar los proveedores y aprueba explícitamente los permisos migrados.

En la CLI, usa `athena-native migration` con `plan-workspace`, `import-workspace`, `verify-workspace` y, para importaciones aptas, `rollback-workspace`. [Comandos de migración y recuperación](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## Evidencia y avisos de la versión

- [Aceptación y benchmarks de la aplicación instalada](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Revisión de seguridad y licencias](docs/release/v0.2.0-security-license-clearance.md) · [Pendientes de la versión](docs/oss-preview-status.md)
- [SBOM CycloneDX para macOS ARM64](docs/release/sbom/athena-0.2.0-aarch64-apple-darwin.cdx.json) · [SBOM CycloneDX para Windows x64](docs/release/sbom/athena-0.2.0-x86_64-pc-windows-msvc.cdx.json)
- [Avisos de terceros](THIRD_PARTY_NOTICES.md) · [Licencia Apache-2.0](LICENSE) · [Privacidad y datos](PRIVACY.md)
