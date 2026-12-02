<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>Um espaço de trabalho local para pesquisa assistida por IA.</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <strong>Português (Brasil)</strong></p>
</div>

**Athena v0.2.0 — Native Rust Developer Preview** usa o mecanismo Rust nativo por padrão como único runtime de desktop. O aplicativo não inclui o Pi SDK nem o processo Node.js `athena-node`.

O Node.js também é usado por ferramentas de desenvolvimento e pelo launcher independente. Ele não é um processo de runtime do produto de desktop.

- **Modelos e rede.** Conecte-se por 15 adaptadores de provedores, incluindo OpenAI Chat Completions e Responses, Anthropic, Gemini, Azure e Ollama. O Credential Broker protege credenciais usando as permissões do sistema operacional. O processamento de imagens multimodais é inteiramente feito em Rust. Provedores e MCP por HTTP compartilham uma política de rede para proxies corporativos e certificados CA personalizados. A inferência remota envia os dados necessários ao provedor selecionado.
- **Fluxo de pesquisa.** Delegue missões numéricas aos Research Bots, acompanhe o trabalho em Team e consulte medições e citações no Research Inspector. Abra rascunhos no editor de manuscritos e PDFs na visualização integrada do PDF.js.
- **Ferramentas e engenharia.** Conecte servidores MCP por stdio ou Streamable HTTP, execute QuickJS e Python em WASI Code Mode e consulte resultados de engenharia nas Engineering Surfaces. [Engineering SDK](docs/engineering/README.md)

## Espaço de trabalho Native para desktop

![O Research Inspector mostra o plano de pesquisa EMG sintético e as tentativas registradas dos workers e do revisor.](docs/integration/evidence/native-research-board.png)

Esta captura mostra o frontend Native empacotado para desktop no Chromium, com respostas Tauri controladas e registros de um estudo EMG sintético. O Research Inspector apresenta o plano, as medições e seu status de verificação. O editor de manuscritos mostra as evidências citadas e a decisão da revisão, e o PDF.js visualiza o manuscrito compilado. [Captura do editor de manuscritos](docs/integration/evidence/native-manuscript-editor.png) · [Evidências das capturas](docs/integration/acceptance-report.md#browser-and-desktop-captures) · [Aceitação e benchmarks do aplicativo instalado](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Segurança e licenças](docs/release/v0.2.0-security-license-clearance.md)

## Início rápido

### Opção A — Instalador ou launcher da versão

A publicação pública da Developer Preview **v0.2.0 está pendente**. Após a publicação, escolha no GitHub Releases o DMG para Apple Silicon ou o instalador NSIS `-setup.exe` para Windows x64. A versão anterior `v0.0.1` contém apenas arquivos do código-fonte. [GitHub Releases](https://github.com/yanaire/athena/releases)

O launcher e os metadados de pacote estão preparados no repositório. Ainda falta publicá-los em registros externos para disponibilizar npm, Homebrew e WinGet. [Preparação da distribuição](docs/desktop-distribution.md)

| Canal | Comando após a publicação |
| --- | --- |
| npm ou Bun | `npx @yanaire/athena` ou `bunx @yanaire/athena`. Acrescente `@preview` ao nome do pacote para usar a Developer Preview. |
| Homebrew | `brew install --cask yanaire/tap/athena` |
| WinGet | `winget install Yanaire.Athena` |

### Opção B — Compilar a partir do código-fonte

Compile na plataforma de destino com Node.js 24+, Python 3, Rust e as ferramentas da plataforma. No macOS, são necessários Xcode Command Line Tools. No Windows, instale Visual Studio C++ Build Tools e Windows SDK.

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

A compilação para macOS gera `Athena.app`. A etapa seguinte cria e verifica um DMG local.

Abra o Athena e, em **Settings → Models & connections**, configure e verifique um modelo para seu espaço de trabalho.

## Plataformas compatíveis

| Plataforma | Distribuição de desktop v0.2.0 |
| --- | --- |
| macOS 13.5+ · Apple Silicon (ARM64) | DMG planejado. Gere `Athena.app` com `npm run desktop:build` e depois crie/verifique o DMG local. Macs Intel (x86_64) não são compatíveis. |
| Windows 10/11 x64 | Instalador NSIS `-setup.exe` planejado. Compile com `npm run desktop:build:windows`. Requer .NET Framework 4.8+ e WebView2. |
| Linux | Plataforma de desenvolvimento para Native CLI, testes do workspace Rust e QA da interface no navegador. Sem instalador de desktop na v0.2.0. |

No Windows, o isolamento gerenciado de subprocessos para solvers externos do Engineering SDK informa `unsupported`. [Matriz de suporte do Engineering](docs/engineering/support.md)

### Primeiro uso e verificação do instalador

A Developer Preview para macOS usa assinatura ad hoc e não tem notarização da Apple. O instalador NSIS para Windows não é assinado (Authenticode `NotSigned`). Mantenha Gatekeeper e SmartScreen ativos. Antes de abrir um instalador, compare o SHA-256 com `SHA256SUMS.txt` e `release-manifest.json` da versão. [Preparação da distribuição](docs/desktop-distribution.md)

## Migrar um espaço de trabalho antigo

A migração é opcional e preserva intacto o espaço de trabalho antigo. Quando o Athena detecta dados antigos, **Settings → Files & history** oferece um plano para revisar e aprovar antes da importação. Os backups SQLite incluem os dados confirmados no WAL. Credenciais e segredos nunca são copiados silenciosamente. Reconecte provedores e aprove explicitamente as permissões migradas se solicitado.

Na CLI, use `athena-native migration` com `plan-workspace`, `import-workspace`, `verify-workspace` e, para importações elegíveis, `rollback-workspace`. [Comandos de migração e recuperação](docs/native-engine/migration-plan.md#review-and-import-a-legacy-workspace)

## Evidências e avisos da versão

- [Aceitação e benchmarks do aplicativo instalado](docs/release/v0.2.0-acceptance-and-benchmarks.md) · [Segurança e licenças](docs/release/v0.2.0-security-license-clearance.md) · [Pendências para a versão](docs/oss-preview-status.md)
- [SBOM CycloneDX para macOS ARM64](docs/release/sbom/athena-0.2.0-aarch64-apple-darwin.cdx.json) · [SBOM CycloneDX para Windows x64](docs/release/sbom/athena-0.2.0-x86_64-pc-windows-msvc.cdx.json)
- [Avisos de terceiros](THIRD_PARTY_NOTICES.md) · [Licença Apache-2.0](LICENSE) · [Privacidade e dados](PRIVACY.md)
