# Installation from source

GitHub Actions verifies desktop builds on **Apple Silicon macOS** and **Windows x64**. The [Korean installation guide](installation.ko.md) includes the platform-specific commands.

| Build computer | Rust target | Build command | Output |
| --- | --- | --- | --- |
| Apple Silicon Mac, macOS 13.5+ | `aarch64-apple-darwin` | `npm run desktop:build` | `src-tauri/target/aarch64-apple-darwin/release/bundle/macos/Athena.app` |
| Windows 10/11 x64 | `x86_64-pc-windows-msvc` | `npm run desktop:build:windows` | `src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/*-setup.exe` |

`npm run desktop:build` selects the native architecture on both supported platforms. The explicit commands verify the host architecture and reject cross-compilation. Intel Mac, Windows ARM64, 32-bit Windows, Linux desktop packaging and a universal macOS binary are outside this candidate. Linux can still run the browser host and analysis tests.

The free Developer Preview uses ad hoc signing on macOS without Apple notarization and an unsigned NSIS installer on Windows. A local build produces files for that computer. GitHub prereleases use the installers and receipts from the same verified run on the merged source commit. Keep Gatekeeper and SmartScreen enabled. [Distribution and verification](desktop-distribution.md)

Install the tools listed in [development](development.md), then from a clean checkout of the candidate run:

```sh
npm ci --ignore-scripts --no-audit --no-fund
npm run desktop:build
```

On Windows use Developer PowerShell for Visual Studio. The npm build commands do not rely on POSIX shell variable assignments. Building needs Node **24.22.3**, Rust **1.99.1**, Python 3, and the platform compiler toolchain. See the [official Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for Xcode Command Line Tools on macOS or Visual Studio **Desktop development with C++**, the Windows SDK and WebView2 on Windows.

## Windows installation

Windows builds and installed applications require [.NET Framework 4.8 or later](https://learn.microsoft.com/en-us/dotnet/framework/install/on-windows-10). Windows 10 version 1903 and later include 4.8; Windows 11 includes 4.8 or 4.8.1. This system runtime runs Athena's small file-permission helper. `npm run windows:prepare` compiles the authored helper with the fixed Windows Framework compiler; the desktop build bundles the result. The installed application never compiles a helper at startup.

The NSIS installer checks the framework before WebView2 and Athena payload installation. A missing or older framework stops installation with an explanatory message; silent (`/S`) installation exits with code `2` without a dialog. It does not download or install the framework itself.

Build on Windows x64 with `npm run desktop:build:windows`, then open the generated `Athena_…_x64-setup.exe` under `bundle/nsis`. The NSIS installer supports English and Korean and installs for the current user. If WebView2 is absent or below **101.0.1210.39**, the installer requests a runtime installation or update and needs an internet connection. Use the current Microsoft WebView2 Evergreen runtime when launching a source-built executable directly. The installed app contains the Native Rust Engine and bundled WASI analysis runtimes. Configure a model provider separately. The minimum WebView2 version comes from [Wry's private browsing mode](https://docs.rs/wry/0.57.4/wry/struct.WebViewBuilder.html#method.with_incognito).

The Windows CI job installs the NSIS package in a disposable directory, verifies the installed runtime, starts the desktop with WebView2, quits it and runs the uninstaller. For the public installer, compare the SHA-256 hash with the official manifest before approving any unknown-publisher or SmartScreen warning.

## Apple Silicon DMG

On Apple Silicon, run `node scripts/check-macos-dmg.mjs` after `npm run desktop:build` to create a DMG under the target's `release/bundle/dmg` directory. The script verifies the image, copies the app from its read-only mount, then verifies and starts that copy with a temporary workspace. The local app has an ad hoc seal. For the public DMG, check its SHA-256 against the official manifest. Gatekeeper can warn on first launch. Keep Gatekeeper and quarantine enabled. [Installer checks and first launch](../README.md#first-launch-and-installer-verification)

Successful desktop verification jobs upload the matching installer and its receipt. The release workflow checks the source revision, run attempt, size and digest before staging a GitHub prerelease. [Staging and channel requirements](desktop-distribution.md)

## Connect a model

Open **Settings → Models & connections**, add a profile and verify the model catalog. Select the model for the project and send a short chat message to check inference. For an autonomous study, select a locally served Ollama model. The study asks before sending search phrases to public literature providers. [Provider compatibility](native-engine/provider-matrix.md) · [Autonomous studies](native-engine/autonomous-study.md)

## Personal local build with ChatGPT

The former Pi-based personal build had a separate sign-in command. For the Native Rust desktop, use the model profiles described above. The earlier revision preserves its setup procedure for maintainers of that build. [Archived personal-build instructions](https://github.com/yanaire/athena/blob/26c34f318ab3d9287c4febea15fde7ce8e5199b6/docs/installation.md#personal-local-build-with-chatgpt)

## Storage and upgrades

The native desktop keeps project data in the OS local data directory under `com.athena.desktop-native`. Use an absolute `ATHENA_NATIVE_DATA_DIR` for an isolated test workspace. Quit the app before backing up the full data directory. Update and remove the application through the channel that installed it. [Data locations and legacy migration](../README.md#workspace-data)
