#!/usr/bin/env python3
"""Build Athena's dependency-free preview from its editable source files."""
from pathlib import Path
import argparse
import base64
import hashlib
import json
import re

ROOT = Path(__file__).resolve().parent
CSS_FILES = ["app.css", "motion/composer.css", "motion/controls.css", "ui/pi-activity.css", "motion/agent-steps.css", "motion/reply.css", "motion/task-list.css", "ui/agent-avatars.css", "ui/workspace-chrome.css", "ui/pi-session-view.css", "ui/workflow-graph.css", "ui/workspace-views.css", "ui/model-settings.css", "ui/provider-profiles.css", "ui/knowledge.css", "ui/surfaces.css", "ui/layout.css", "ui/resize.css", "ui/settings.css", "ui/pi-workbench.css", "ui/pi-shell.css", "ui/chat-model-picker.css", "ui/research-records.css", "ui/conversation-stream.css", "ui/extensions.css", "ui/research-board.css", "ui/project-graph.css", "ui/polish.css", "ui/research-team.css", "ui/command-palette.css", "ui/hyra-workspace.css", "ui/paper-studio.css", "ui/workspace-hub.css", "ui/redesign.css", "ui/surface-workspace.css", "ui/workspace-shell.css", "ui/v060-research-cockpit.css", "ui/unified-chat-canvas.css", "ui/side-view-workbench.css", "ui/group-chat-roster.css", "ui/athena-minimal-core.css", "ui/athena-settings-redesign.css", "ui/autonomous-research-loop.css", "ui/paper-reader-translate.css", "ui/real-pty-terminal.css"]
JS_FILES = ["ui/activity-labels.js", "ui/markdown.js", "ui/engine-adapter.js", "ui/moonshot-live-artifact-bus.js", "ui/pi-activity.js", "ui/pi-runtime.js", "motion/composer.js", "motion/controls.js", "motion/agent-steps.js", "motion/reply.js", "motion/task-list.js", "ui/agent-avatars.js", "ui/workspace-store.js", "ui/workspace-session.js", "ui/research-records.js", "ui/research-board.js", "ui/manuscripts.js", "ui/project-graph.js", "ui/research-flow.js", "ui/result-files.js", "ui/workflow-graph.js", "ui/surfaces-contract.js", "ui/mcp-app-host.js", "ui/surface-renderer.js", "ui/engineering-renderers.js", "ui/surface-csv-viewer.js", "ui/surface-signal-viewer.js", "ui/surface-nifti-viewer.js", "ui/surface-workspace.js", "ui/plugin-surface-guest.js", "ui/surface-sdk.js", "ui/surface-notebook.js", "ui/workspace-shell.js", "ui/workspace-views.js", "ui/connection-manager.js", "ui/model-settings.js", "ui/provider-profiles.js", "ui/extensions.js", "ui/knowledge.js", "ui/workspace-chrome.js", "ui/pi-session-view.js", "ui/conversation-stream.js", "ui/surfaces.js", "ui/resize.js", "ui/settings.js", "ui/pi-workbench.js", "ui/chat-model-picker.js", "ui/research-team.js", "ui/command-palette.js", "ui/hyra-workspace.js", "ui/paper-studio.js", "ui/workspace-hub.js", "ui/v060-research-cockpit.js", "ui/unified-chat-canvas.js", "ui/side-view-workbench.js", "ui/group-chat-roster.js", "ui/autonomous-research-loop.js", "ui/paper-reader-translate.js", "ui/computer-use-panel.js", "ui/embedded-browser-panel.js", "ui/real-pty-terminal.js", "ui/native-chatgpt-oauth.js", "app.js"]
NATIVE_SCRIPTS = [
    "vendor/lucide.min.js", "ui/activity-labels.js", "ui/markdown.js",
    "ui/engine-adapter.js", "ui/moonshot-live-artifact-bus.js", "ui/pi-activity.js", "motion/composer.js",
    "motion/controls.js", "ui/pi-session-view.js", "ui/conversation-stream.js",
    "ui/workflow-graph.js", "ui/resize.js", "ui/settings.js", "ui/research-team.js", "ui/command-palette.js", "ui/surfaces.js",
    "ui/surfaces-contract.js", "ui/mcp-app-host.js", "ui/surface-renderer.js", "ui/engineering-renderers.js", "ui/surface-csv-viewer.js", "ui/surface-signal-viewer.js", "ui/surface-nifti-viewer.js", "ui/surface-workspace.js", "ui/surface-sdk.js", "ui/surface-notebook.js", "ui/workspace-shell.js",
    "ui/native-optimize.js", "ui/v060-research-cockpit.js", "ui/unified-chat-canvas.js", "ui/side-view-workbench.js", "ui/group-chat-roster.js", "ui/autonomous-research-loop.js", "ui/paper-reader-translate.js", "ui/computer-use-panel.js", "ui/embedded-browser-panel.js", "ui/real-pty-terminal.js", "ui/native-study.js", "ui/native-analysis.js", "ui/native-engineering.js", "ui/native-knowledge.js", "ui/native-research-actions.js", "ui/native-results.js", "ui/native-browser.js", "ui/native-measurements.js",
    "ui/native-literature-evidence.js", "ui/native-notebook.js", "ui/native-plugin-sdk.js", "ui/native-compute.js",
    "ui/native-local-ai.js", "ui/native-engineering-v2.js", "ui/native-research-bundle.js", "ui/native-workspace-state.js", "ui/native-workspace-bridge.js",
    "ui/extensions.js", "ui/native-extensions.js", "ui/native-provider-settings.js", "ui/native-migration.js", "ui/native-chat-controls.js", "ui/native-signal-rms.js", "ui/native-chatgpt-oauth.js", "integrations/native-desktop.js",
]


def source(name):
    return (ROOT / name).read_text(encoding="utf-8")


def versioned_shell(body):
    config = ROOT.parents[1] / "src-tauri" / "tauri.conf.json"
    version = json.loads(config.read_text(encoding="utf-8"))["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("Athena product version must use three numeric components")
    return body.replace('id="athena-codex"', f'id="athena-codex" data-athena-version="{version}"', 1)


def asset_uri(name):
    mime = "application/pdf" if name.endswith(".pdf") else "image/png"
    return "data:" + mime + ";base64," + base64.b64encode((ROOT / name).read_bytes()).decode("ascii")


def embed_assets(content):
    for name in ["assets/athena-icon-128.png", "assets/athena-icon-32.png", "assets/sample-research-note.pdf"]:
        content = content.replace(name, asset_uri(name))
    return content


def script_text(content):
    return "\n" + re.sub(r"</(?=script)", r"<\\/", embed_assets(content), flags=re.I) + "\n"


def script(text):
    return f"<script>{text}</script>\n"


def script_integrity(data):
    return "sha256-" + base64.b64encode(hashlib.sha256(data).digest()).decode("ascii")


def build(inline_path=None, show_settings=False, show_agents=False):
    styles = "<style>\n" + "\n".join(source(name) for name in CSS_FILES) + "\n</style>\n"
    body = embed_assets(versioned_shell(source("app.html")))
    hosted = script_text("if(window.AthenaHosted===true||(/^https?:$/.test(location.protocol)&&location.pathname==='/'))document.documentElement.dataset.athenaHosted='true';")
    vendor = script_text(source("vendor/lucide.min.js"))
    sdk, guest_integrity = preview_plugin_surfaces()
    workspace = script_text("\n;\n".join(sdk if name == "ui/surface-sdk.js" else source(name) for name in JS_FILES))
    hashes = [script_integrity(text.encode("utf-8")) for text in (hosted, vendor, workspace)]
    script_hashes = " ".join(f"'{digest}'" for digest in [*hashes, guest_integrity])
    standalone = (
        '<!doctype html>\n<html lang="en">\n<head>\n'
        '<meta charset="utf-8">\n<meta name="viewport" content="width=device-width, initial-scale=1">\n'
        # The document and knowledge viewers embed local PDFs as data: and blob: objects.
        '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; '
        f"script-src 'self' {script_hashes}; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; "
        'font-src \'self\' data:; media-src data: blob:; object-src data: blob:; '
        'frame-src \'none\'; child-src \'none\'; connect-src \'self\' http://127.0.0.1:* http://localhost:*; '
        'base-uri \'none\'; form-action \'none\';">\n'
        '<title>Athena · Research workspace</title>\n'
        '<meta name="description" content="Athena research workspace with resizable panels, inline agent activity, tool execution, workflows, artifacts, model preferences, and project knowledge.">\n'
        + script(hosted)
        +
        '<link rel="icon" type="image/png" href="' + asset_uri("assets/athena-icon-32.png") + '">\n'
        '<style>body{margin:0;background:#fff}noscript{display:block;padding:24px;font-family:system-ui}</style>\n'
        + styles + '</head>\n<body>\n' + body
        + '<noscript>Enable JavaScript to use the conversation, panels, and settings.</noscript>\n'
        + script(vendor) + script(workspace)
        + '</body>\n</html>\n'
    )
    output = ROOT / "athena-preview.html"
    output.write_bytes(standalone.encode("utf-8"))
    print(f"Built {output.name} ({output.stat().st_size:,} bytes)")
    if inline_path:
        path = Path(inline_path)
        inline_styles = "<style>#athena-codex{height:min(860px,100dvh);min-height:0}@media(max-width:760px){#athena-codex{height:min(820px,100dvh)}}</style>\n"
        initial_view = ""
        if show_agents:
            initial_view = script(script_text("window.AthenaApp?.openWorkspace('timeline');"))
        elif show_settings:
            initial_view = script(script_text("window.AthenaApp?.openSettings('general');"))
        scripts = "".join(script(script_text(source(name))) for name in JS_FILES)
        path.write_text(styles + inline_styles + body + "\n" + scripts + initial_view, encoding="utf-8")
        assert path.stat().st_size < 1024 * 1024
        print(f"Built inline preview ({path.stat().st_size:,} bytes)")


def native_plugin_surfaces():
    pins, guests = {}, []
    catalog = ROOT.parents[1] / "examples" / "plugins"
    for plugin_id in ("rc-circuit-analyzer", "biosignal-stats", "csv-experiment-compare"):
        directory = catalog / plugin_id
        manifest = json.loads((directory / "plugin.json").read_text(encoding="utf-8"))
        surface, = manifest["surfaces"]
        if (manifest["plugin_id"] != plugin_id or surface["entry"] != "surface.html"
                or manifest["network_requirements"] or any(surface["csp"].values())):
            raise ValueError(f"Expected a bundled offline surface for {plugin_id}")
        html = (directory / "surface.html").read_text(encoding="utf-8")
        markup, first, tail = html.partition("<script>")
        javascript, last, end = tail.partition("</script>")
        if not first or not last or re.search(r"<\s*/?\s*script\b", markup + end, re.I):
            raise ValueError(f"Expected one inline script in {plugin_id}/surface.html")
        pins[plugin_id] = dict(html=html, version=manifest["version"], surfaceId=surface["id"],
                               placement=surface["placement"])
        guests.append(f"{json.dumps(plugin_id)}: {{ html: {json.dumps(markup + end)}, run() {{\n{javascript}\n}} }}")
    sdk = source("ui/surface-sdk.js").replace("/* packaged surface pins */ null", json.dumps(pins))
    guest = source("ui/plugin-surface-guest.js").replace(
        "/* packaged guest entries */ null", "{\n" + ",\n".join(guests) + "\n}"
    )
    return sdk, guest


def preview_plugin_surfaces():
    sdk, guest = native_plugin_surfaces()
    data = guest.encode("utf-8")
    digest = script_integrity(data)
    uri = "data:text/javascript;base64," + base64.b64encode(data).decode("ascii")
    # The opaque iframe inherits the preview CSP, so both policies require the guest's SRI hash.
    replacements = (
        ("script.src = new URL('/native-assets/plugin-surface-guest.js', window.location.href).href;",
         f"script.src = {json.dumps(uri)};\n        script.integrity = {json.dumps(digest)};"),
        ("'script-src ' + script.src", "`script-src '${script.integrity}'`"),
    )
    for original, replacement in replacements:
        if sdk.count(original) != 1:
            raise ValueError(f"Expected one packaged guest reference in ui/surface-sdk.js: {original}")
        sdk = sdk.replace(original, replacement, 1)
    return sdk, digest


def build_native(check=False):
    output = ROOT.parents[1] / "src-tauri" / "frontend"
    shared_shell = re.sub(r"<!-- legacy-only -->.*?<!-- /legacy-only -->", "", source("app.html"), flags=re.DOTALL)
    # Use the WebView's modal focus and accessibility semantics for native editors.
    shared_shell = re.sub(r'<section class="ac-dialog" role="dialog"([^>]*)>(.*?)</section>',
                          r'<dialog class="ac-dialog" tabindex="-1"\1>\2</dialog>', shared_shell, flags=re.DOTALL)
    shared_shell = shared_shell.replace("RC filter validation", "Research workspace")
    shared_shell = shared_shell.replace("Biosignal circuits", "").replace("UI preview · sample data", "")
    body = embed_assets(versioned_shell(shared_shell)).replace(
        'id="athena-codex"', 'id="athena-codex" data-native-desktop="true"', 1
    )
    sdk, guest = native_plugin_surfaces()
    files = {
        "native.html": (
            '<!doctype html>\n<html lang="en">\n<head>\n'
            '<meta charset="utf-8">\n<meta name="viewport" content="width=device-width, initial-scale=1">\n'
            '<title>Athena · Research workspace</title>\n'
            '<link rel="stylesheet" href="./native-assets/workspace.css">\n'
            '<script src="./native-assets/workspace.js" defer></script>\n'
            '</head>\n<body>\n' + body + '\n</body>\n</html>\n'
        ),
        # The final workspace rules override shared and native desktop styles.
        "native-assets/workspace.css": "\n".join(source(name) for name in [*CSS_FILES[:-9], "ui/native-desktop.css", *CSS_FILES[-9:]]),
        "native-assets/workspace.js": "\n;\n".join(
            embed_assets(sdk if name == "ui/surface-sdk.js" else source(name)) for name in NATIVE_SCRIPTS
        ),
        "native-assets/plugin-surface-guest.js": guest,
    }
    for name, content in files.items():
        path = output / name
        data = content.encode("utf-8")
        if check:
            if not path.is_file() or path.read_bytes().replace(b"\r\n", b"\n") != data:
                raise SystemExit(f"{name} is stale. Run build.py --native.")
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            print(f"Built {name} ({len(data):,} bytes)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--inline", help="Optional conversation preview fragment destination")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true", help="Rebuild both preview and native bundles")
    mode.add_argument("--native", action="store_true", help="Build the bundled Tauri workspace")
    mode.add_argument("--check-native", action="store_true", help="Verify the bundled Tauri workspace")
    preview = parser.add_mutually_exclusive_group()
    preview.add_argument("--show-settings", action="store_true", help="Open Settings in the inline preview only")
    preview.add_argument("--show-agents", action="store_true", help="Open Agents in the inline preview only")
    args = parser.parse_args()
    if args.write:
        build(args.inline, args.show_settings, args.show_agents)
        build_native()
    elif args.native or args.check_native:
        build_native(args.check_native)
    else:
        build(args.inline, args.show_settings, args.show_agents)
