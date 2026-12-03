<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>Un espacio de trabajo local para la investigación asistida por IA.</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <strong>Español</strong> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

**Athena v0.3.0 — Native Rust Release Candidate / Developer Preview** utiliza el motor Rust nativo como único entorno de ejecución de escritorio. La aplicación no incluye el Pi SDK ni el proceso auxiliar de Node.js `athena-node`.

Node.js también se usa en herramientas de desarrollo y en el launcher independiente. No es un proceso de runtime del producto de escritorio.

- **Modelos y red.** Conecta con 15 adaptadores de proveedores, entre ellos OpenAI Chat Completions y Responses, Anthropic, Gemini, Azure y Ollama. Credential Broker protege las credenciales con los permisos del sistema operativo. La entrada de imágenes multimodales se procesa íntegramente en Rust. Los proveedores y MCP por HTTP comparten una política de red para proxies empresariales y certificados CA personalizados. La inferencia remota envía los datos necesarios al proveedor seleccionado.
- **Flujo de investigación.** Delega misiones numéricas en Research Bots, sigue el trabajo en Team y revisa mediciones y citas en Research Inspector. Abre borradores en el editor de manuscritos y PDF en la vista integrada de PDF.js.
- **Herramientas e ingeniería.** Conecta servidores MCP mediante stdio o Streamable HTTP, ejecuta QuickJS y Python en Code Mode con WASI y consulta resultados de ingeniería en Engineering Surfaces. [Engineering SDK](docs/engineering/README.md)

## Novedades de v0.3.0

- **Optimize.** Ejecuta un ciclo de investigación autónomo con el proveedor de modelos que hayas configurado. La optimización adaptativa ajusta cada ensayo a partir de las mediciones anteriores. Los puntos de control guardados permiten reanudar la investigación después de reiniciar Athena.
- **Ingeniería multiplataforma.** Consulta los diagnósticos de los solucionadores asociados a una política de ejecución fija. En las plataformas compatibles, los solucionadores autorizados se ejecutan de forma aislada. En Windows x64, el aislamiento de solucionadores externos sigue figurando como `unsupported`. [Matriz de soporte de Engineering](docs/engineering/support.md)
- **Datos científicos y visores.** Explora archivos CSV de gran tamaño dentro del proyecto. El visor de señales EMG/ECG/EEG/EDA de 8 canales utiliza una pirámide de mínimos y máximos para conservar los picos al cambiar de escala. El visor NIfTI 3D admite `.nii.gz`, respeta el espaciado físico de los vóxeles y ofrece las vistas Single Slice, Slab MIP, 4× Overview y Oblique MPR.
- **Bibliografía y evidencias locales.** El cliente bibliográfico consulta siete proveedores con verificación estricta de los certificados TLS. Puedes citar pasajes concretos de un PDF y exportar referencias en BibTeX o CSL-JSON. Cada proyecto tiene su propio índice SQLite FTS5 y ordena los resultados por relevancia con BM25.

Computer Use está previsto para v0.4.0 y está desactivado en v0.3.0. [PR #64](https://github.com/yanaire/athena/pull/64)

## Espacio de trabajo de escritorio Native

![Research Inspector muestra el plan de investigación EMG sintético y los intentos registrados del equipo y del revisor.](docs/integration/evidence/native-research-board.png)

La captura muestra el frontend Native empaquetado para escritorio en Chromium, con respuestas Tauri controladas y registros de un estudio EMG sintético. En Research Inspector se pueden consultar el plan, las mediciones y su estado de verificación. El editor de manuscritos muestra las evidencias citadas y la decisión de revisión, y PDF.js previsualiza el manuscrito compilado. [Captura del editor de manuscritos](docs/integration/evidence/native-manuscript-editor.png) · [Evidencia de las capturas](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [Aceptación y benchmarks de la aplicación instalada (v0.2.0)](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Revisión de seguridad y licencias (v0.2.0)](docs/release/v0.2.0-security-license-clearance.md)

## Inicio rápido

### Opción A — Instalación y actualización

La publicación de v0.3.0 en GitHub Releases está pendiente. Faltan las pruebas de aceptación de la interfaz gráfica en equipos físicos Mac con Apple Silicon y PC con Windows 11 x64, las comprobaciones con modelos y API reales y la aprobación final de seguridad. Cuando se publique, elige el DMG para Apple Silicon o el instalador NSIS (`-setup.exe`) para Windows x64. [GitHub Releases](https://github.com/yanaire/athena/releases)

Al actualizar desde v0.2.0 o v0.2.1, se conserva tu espacio de trabajo SQLite local (`PRAGMA user_version = 1`). Los nuevos conjuntos de datos científicos y el índice de evidencias del proyecto se guardan en archivos independientes junto a la base de datos del espacio de trabajo.

La distribución a través de npm/Bun, Homebrew y WinGet también está pendiente. [Preparación de la distribución](docs/desktop-distribution.md)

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

| Plataforma | Distribución de escritorio prevista para la versión candidata v0.3.0 |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | DMG previsto. Genera `Athena.app` con `npm run desktop:build` y luego crea/verifica el DMG local. Los Mac Intel (x86_64) no son compatibles. |
| Windows 10/11 x64 | Instalador NSIS `-setup.exe` previsto. Compila con `npm run desktop:build:windows`. Requiere .NET Framework 4.8+ y WebView2. |
| Linux | Plataforma de desarrollo para Native CLI, pruebas del espacio Rust y QA de la interfaz en navegador. Sin instalador de escritorio en v0.3.0. |

### Primer inicio y verificación del instalador

En esta versión candidata aún están por verificar la firma Developer ID y la notarización de Apple en macOS, así como la firma Authenticode en Windows. Mantén **Gatekeeper y SmartScreen activos**. Una vez publicado el instalador, compara su SHA-256 con los valores de `SHA256SUMS.txt` y `release-manifest.json` antes de abrirlo. [Preparación de la distribución](docs/desktop-distribution.md)

## Migrar un espacio de trabajo anterior

La migración es opcional y conserva intacto el espacio de trabajo anterior. Cuando Athena detecta datos heredados, **Settings → Files & history** ofrece un plan para revisar y aprobar antes de importar. Los respaldos SQLite incluyen los datos confirmados en WAL. Las credenciales y los secretos nunca se copian sin aviso. Si se solicita, vuelve a conectar los proveedores y aprueba explícitamente los permisos migrados.

En la CLI, usa `athena-native migration` con `plan-workspace`, `import-workspace`, `verify-workspace` y, para importaciones aptas, `rollback-workspace`. [Comandos de migración y recuperación](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## Evidencia y avisos de la versión

- [Versión candidata v0.3.0](docs/release/v0.3.0-release-candidate.md) · [Pruebas de aceptación en equipos físicos](docs/release/phase3-real-device-acceptance.md)
- [SBOM CycloneDX para macOS ARM64](docs/release/sbom/athena-0.3.0-aarch64-apple-darwin.cdx.json) · [SBOM CycloneDX para Windows x64](docs/release/sbom/athena-0.3.0-x86_64-pc-windows-msvc.cdx.json)
- v0.2.0 · [Aceptación y benchmarks de la aplicación instalada](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Revisión de seguridad y licencias](docs/release/v0.2.0-security-license-clearance.md) · [Estado de la versión preliminar de código abierto](docs/oss-preview-status.md)
- [Avisos de terceros](THIRD_PARTY_NOTICES.md) · [Licencia Apache-2.0](LICENSE) · [Privacidad y datos](PRIVACY.md)
