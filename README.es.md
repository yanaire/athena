<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>Un espacio de trabajo local para investigar con ayuda de la IA.</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <strong>Español</strong> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a></p>
</div>

Athena reúne el chat con modelos, los Research Bots, los proyectos y los resultados de investigación en una aplicación de escritorio. En **Team**, **Flow**, **Results** y **Tools** del Research Inspector puedes seguir las tareas delegadas, consultar su ejecución y descargar los resultados. Los modelos, complementos, conexiones MCP, habilidades y dispositivos se gestionan desde el espacio de trabajo y Settings. Si utilizas un modelo remoto, los datos necesarios para la inferencia se envían a su proveedor.

## Demostración en el navegador

![Athena recibe un CSV y un archivo de circuito, hace los cálculos y muestra el flujo de trabajo y los resultados guardados.](ui-evidence/recordings/athena-live-workflow.gif)

Grabado con el servidor de Athena en Linux y la interfaz abierta en un navegador. Las herramientas calcularon una media de **19 mV** y una constante de tiempo de **1 ms**. El navegador descargó las estadísticas guardadas. La grabación utiliza respuestas de prueba para el modelo. [Prueba de aceptación en navegador](athena-backend-handoff/athena-codex-ui/qa/chat-browser-test.mjs)

## Inicio rápido

La **versión preliminar para desarrolladores de Athena v0.2.0** está en preparación. v0.0.1 ofrece archivos de código fuente. Los instaladores de escritorio y los canales de distribución indicados abajo están pendientes de publicación. [GitHub Releases](https://github.com/yanaire/athena/releases) · [Registro de aceptación](docs/integration/unified-engineering-release-acceptance.md)

La compilación candidata de M7 con Rust nativo se genera por separado en Apple Silicon y Windows x64 con `npm run desktop:build:native`. La publicación requiere validar los proveedores, la migración del espacio de trabajo, la instalación y las condiciones de redistribución. [Estado y compilación de M7](docs/native-engine/m7-cutover.md)

Para probar este código en macOS o Linux, utiliza Node.js 24.22.3, Python 3 y un servidor compatible con OpenAI que admita respuestas en streaming y llamadas a herramientas. Sustituye la dirección y el identificador del modelo por los de tu servidor.

```sh
npm ci --ignore-scripts
python3 athena-backend-handoff/athena-codex-ui/build.py
ATHENA_ENDPOINT=http://127.0.0.1:8080/v1 ATHENA_MODEL=athena-local npm start
```

Abre <http://127.0.0.1:4317>. En **Settings → Models & connections**, selecciona un modelo, verifica la conexión y guarda el perfil. Abre o crea un proyecto e inicia una conversación de investigación. Consulta los pasos para PowerShell y otros proveedores en la [guía de instalación desde el código fuente](docs/installation.md) y la [guía de modelos](docs/model-providers.md).

## Instalación de escritorio y plataformas compatibles

| Plataforma | Compilación | Instalador previsto |
| --- | --- | --- |
| macOS 13.5 o posterior · Apple Silicon | `npm run desktop:build` | DMG para Apple Silicon |
| Windows 10/11 x64 | `npm run desktop:build:windows` | NSIS `-setup.exe` |
| Linux | Servidor para el navegador y pruebas de desarrollo | Sin instalador de escritorio |

Instala los [requisitos de compilación](docs/installation.md) y compila en la plataforma correspondiente. En macOS, copia `Athena.app` completa a Aplicaciones y ábrela desde Finder, Launchpad o Spotlight. En Windows, ejecuta el instalador NSIS generado y abre **Athena** desde Inicio. Windows requiere .NET Framework 4.8 o posterior y WebView2. La instalación, actualización y desinstalación de las descargas públicas requieren pruebas en cada plataforma.

| Canal | Estado actual |
| --- | --- |
| npm y Bun | `@yanaire/athena` está pendiente de publicación. |
| Homebrew | El cask `yanaire/tap/athena` está pendiente de publicación. |
| WinGet | `Yanaire.Athena` está pendiente de registro público. |
| GitHub Releases | v0.0.1 ofrece código fuente. Cuando se publique la versión de escritorio, comprueba el SHA-256 del instalador para tu arquitectura. |

El comando previsto `athena doctor` comprobará la compatibilidad de la plataforma y el estado de la instalación. Hasta su publicación, consulta los [requisitos](docs/installation.md) y las [limitaciones conocidas](docs/known-limitations.md).

### Primer inicio, seguridad y conservación de datos

- **macOS.** Las compilaciones candidatas llevan firma ad hoc y carecen de notarización de Apple. Si Gatekeeper muestra una advertencia, comprueba el origen y el SHA-256 antes de seguir las indicaciones de Apple. [Soporte de Apple](https://support.apple.com/es-es/102445)
- **Windows.** El instalador NSIS candidato no está firmado. SmartScreen o Smart App Control pueden mostrar avisos o bloquearlo. Comprueba los datos del editor y el SHA-256 publicado. [Guía de Microsoft](https://support.microsoft.com/en-us/windows/security/windows-security/app-browser-control-in-the-windows-security-app)
- **Actualización y desinstalación.** Utiliza el mismo canal con el que instalaste Athena. Si compilaste desde el código fuente, sustituye la aplicación en macOS, o usa el nuevo instalador NSIS y **Aplicaciones instaladas** en Windows. Haz antes una copia de seguridad. Pi usa `~/.athena/workspace` de forma predeterminada y admite `ATHENA_DATA_DIR`. Conserva también el espacio independiente de Native Rust y las carpetas de proyectos para guardar conversaciones, ajustes y resultados. [Privacidad y datos](PRIVACY.md)

## Complementos de ingeniería y Surfaces

Pi es el motor predeterminado. El motor opcional Native Rust habilita el Engineering SDK y las vistas Surfaces integradas. Consulta la [guía del SDK](docs/engineering/README.md) y usa `athena-native plugin` para listar el catálogo, instalar la versión seleccionada con un CPython 3.12 autorizado o un ejecutable local compatible y habilitarla en el proyecto. Revisa y aprueba cada ejecución. La [matriz de soporte](docs/engineering/support.md) recoge las pruebas en Linux, la aceptación pendiente en macOS y los paquetes que muestran `unsupported` en Windows.

[Desarrollo](docs/development.md) · [Limitaciones conocidas](docs/known-limitations.md) · [Licencia Apache-2.0](LICENSE) · [Avisos de terceros](THIRD_PARTY_NOTICES.md) · [Requisitos de publicación](docs/oss-preview-status.md) · [Preparación de la distribución](docs/desktop-distribution.md)
