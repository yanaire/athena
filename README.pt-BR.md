<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/icon-dark.png">
    <img src="assets/icon-light.png" width="112" height="112" alt="Athena">
  </picture>
  <h1>Athena</h1>
  <p><strong>Um espaço de trabalho local para pesquisa assistida por IA.</strong></p>
  <p><a href="README.md">English</a> · <a href="README.ko.md">한국어</a> · <a href="README.ja.md">日本語</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <strong>Português (Brasil)</strong></p>
</div>

O Athena reúne conversas com modelos, Research Bots, projetos e resultados em um aplicativo de desktop. Use **Team**, **Flow**, **Results** e **Tools** no Research Inspector para acompanhar tarefas delegadas, consultar a execução e baixar os resultados. Modelos, plugins, conexões MCP, habilidades e dispositivos são gerenciados no espaço de trabalho e em Settings. Com um modelo remoto, as informações necessárias à inferência são enviadas ao provedor.

## Demonstração no navegador

![O Athena recebe arquivos CSV e de circuito, faz os cálculos e exibe o fluxo de trabalho e os resultados salvos.](ui-evidence/recordings/athena-live-workflow.gif)

Gravação do Athena rodando em Linux com a interface aberta no navegador. As ferramentas calcularam a média de **19 mV** e a constante de tempo de **1 ms**. O navegador baixou a estatística salva. A gravação usa respostas de teste do modelo. [Teste de aceitação no navegador](athena-backend-handoff/athena-codex-ui/qa/chat-browser-test.mjs)

## Início rápido

A **prévia para desenvolvedores do Athena v0.2.0** está em preparação. A versão v0.0.1 oferece arquivos de código-fonte. Os instaladores de desktop e os canais abaixo aguardam publicação. [GitHub Releases](https://github.com/yanaire/athena/releases) · [Registro de aceitação da integração](docs/integration/unified-engineering-release-acceptance.md)

A versão candidata M7 em Rust nativo é compilada separadamente no Apple Silicon e no Windows x64 com `npm run desktop:build:native`. A publicação depende da validação dos provedores, da migração do espaço de trabalho, da instalação e das condições de redistribuição. [Status e compilação do M7](docs/native-engine/m7-cutover.md)

Para testar no macOS ou Linux, use Node.js 24.22.3, Python 3 e um servidor compatível com OpenAI com suporte a respostas em streaming e chamadas de ferramentas. Substitua o endereço e o ID do modelo pelos valores do seu servidor.

```sh
npm ci --ignore-scripts
python3 athena-backend-handoff/athena-codex-ui/build.py
ATHENA_ENDPOINT=http://127.0.0.1:8080/v1 ATHENA_MODEL=athena-local npm start
```

Abra <http://127.0.0.1:4317>. Em **Settings → Models & connections**, selecione o modelo, verifique a conexão e salve o perfil. Abra ou crie um projeto e inicie uma conversa de pesquisa. Consulte os passos para PowerShell e outros provedores no [guia de instalação a partir do código-fonte](docs/installation.md) e no [guia de modelos](docs/model-providers.md).

## Instalação de desktop e plataformas compatíveis

| Plataforma | Compilação | Instalador previsto |
| --- | --- | --- |
| macOS 13.5 ou posterior · Apple Silicon | `npm run desktop:build` | DMG para Apple Silicon |
| Windows 10/11 x64 | `npm run desktop:build:windows` | NSIS `-setup.exe` |
| Linux | Servidor para navegador e testes de desenvolvimento | Sem instalador de desktop |

Instale os [pré-requisitos](docs/installation.md) e compile na plataforma de destino. No macOS, copie o pacote `Athena.app` inteiro para Aplicativos e abra-o pelo Finder, Launchpad ou Spotlight. No Windows, execute o instalador NSIS gerado e abra **Athena** no menu Iniciar. Windows exige .NET Framework 4.8 ou posterior e WebView2. A instalação, a atualização e a remoção dos arquivos públicos ainda precisam ser validadas em cada plataforma.

| Canal | Situação |
| --- | --- |
| npm e Bun | Publicação de `@yanaire/athena` pendente. |
| Homebrew | Publicação do cask `yanaire/tap/athena` pendente. |
| WinGet | Registro público de `Yanaire.Athena` pendente. |
| GitHub Releases | A v0.0.1 contém código-fonte. Após a publicação da versão de desktop, escolha o instalador da sua arquitetura e confira o SHA-256. |

O comando previsto `athena doctor` verificará a compatibilidade da plataforma e o estado da instalação. Até a publicação, consulte os [pré-requisitos](docs/installation.md) e as [limitações conhecidas](docs/known-limitations.md).

### Primeiro uso, segurança e preservação dos dados

- **macOS.** Os candidatos usam assinatura ad hoc e não têm notarização da Apple. Se o Gatekeeper mostrar um aviso, verifique a origem e o SHA-256 antes de seguir as instruções da Apple. [Suporte da Apple](https://support.apple.com/pt-br/102445)
- **Windows.** O instalador NSIS candidato não tem assinatura. O SmartScreen ou o Controle Inteligente de Aplicativos pode emitir alertas ou bloqueá-lo. Confira as informações do editor e o SHA-256 publicado. [Guia da Microsoft](https://support.microsoft.com/en-us/windows/security/windows-security/app-browser-control-in-the-windows-security-app)
- **Atualização e remoção.** Use o canal de instalação original. Para uma compilação local, substitua o aplicativo no macOS, ou use o novo NSIS e **Aplicativos instalados** no Windows. Faça primeiro uma cópia de segurança. O Pi usa `~/.athena/workspace` por padrão e aceita `ATHENA_DATA_DIR`. Preserve também o espaço separado do Native Rust e as pastas de projeto para manter conversas, configurações e resultados. [Privacidade e dados](PRIVACY.md)

## Plugins de engenharia e Surfaces

O Pi é o mecanismo padrão. O Native Rust é opcional e habilita o Engineering SDK e as Surfaces integradas. No [guia do SDK](docs/engineering/README.md), use `athena-native plugin` para consultar o catálogo, instalar uma versão específica com CPython 3.12 aprovado ou um executável local compatível e habilitar o plugin no projeto. Revise e aprove cada execução. A [matriz de suporte](docs/engineering/support.md) registra os testes reais em Linux, a validação pendente no macOS e os pacotes com status `unsupported` no Windows.

[Desenvolvimento](docs/development.md) · [Limitações conhecidas](docs/known-limitations.md) · [Licença Apache-2.0](LICENSE) · [Avisos de terceiros](THIRD_PARTY_NOTICES.md) · [Pendências de publicação](docs/oss-preview-status.md) · [Preparação da distribuição](docs/desktop-distribution.md)
