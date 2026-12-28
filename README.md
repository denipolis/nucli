<p align="center">
  <img src="docs/banner.png" width="100%" alt="Nucli"/>
</p>

### Nucli is an agents-first terminal for macOS, Linux and Windows. It launches the agent CLIs you already use in real terminal tabs and organizes them by project.

## Features

- Projects and workspaces with any number of agent and shell tabs, split panes and a terminal panel per project
- Automatic agent detection with live status, notifications and resumable conversations
- Review what agents change: live git diffs, staging, commits, a commit graph, and a file view you can edit in place
- Chat view: Claude Code, Codex, pi and Gemini CLI tabs read as a chat with an input box, and their questions and menus show as cards you click
- Nucleus: one agent per workspace, in a mode of its own, that starts, follows and checks your other agents through the `nucli` command and hands you their changes to approve or decline
- A fast square monospace UI in Rust, with themes, tree-sitter highlighting and a command palette for everything
- Uplink: one network for all your computers and your phone, direct and end-to-end encrypted, with no server in between. Add a device once, then open the projects of any computer beside your local ones, let agents start agents and run commands on any of them, and hand a running task over to another computer
- Nucli Uplink, an iPhone and iPad app to watch and steer all of it from your phone
- A settings page, backed by plain JSON files you can also edit
- No telemetry; no network calls except Uplink and the usage limits chip, both off until you turn them on, and the update check, which `auto_update` `off` stops

## Installing

Download the build for your system from [Releases](https://github.com/denipolis/nucli/releases).

- **macOS**: open `Nucli-*.dmg` and drag `Nucli.app` to `Applications`. Builds are not notarized, so run `xattr -dr com.apple.quarantine /Applications/Nucli.app` once.
- **Linux**: unpack `nucli-*.tar.gz` and run `nucli`. It needs Vulkan drivers and `libxkbcommon-x11`.
- **Windows**: run `Nucli-*-setup.exe`. It installs Nucli for your user, without admin rights, into `%LOCALAPPDATA%\Programs\Nucli`, adds it to the Start menu and its folder to your `PATH` for the `nucli` command, and uninstalls from Apps & features. Or unpack `Nucli-*.zip` anywhere and run `nucli.exe`. Builds are not signed, so SmartScreen shows "Windows protected your PC" for a new release: click More info, then Run anyway.
- **iPhone and iPad**: Nucli Uplink has no App Store build. [Build it on a Mac](mobile/README.md) and install it on your phone.

On macOS and Linux, `./scripts/install_latest_github.sh` (needs `gh`) installs the latest release.

## Building

Requires a recent stable Rust. On Linux, also the development packages listed in `.github/workflows/build.yml`.

1. `git clone https://github.com/denipolis/nucli.git`
2. `cd nucli`
3. `cargo run`

A debug build is called Nucli Dev and keeps its own settings and data, so it is safe next to an installed Nucli. `./scripts/package.sh` builds the release archive for your system into `dist/`.

## Documentation

- [Behavior](docs/SPEC.md)
- [Keybindings](docs/KEYBINDINGS.md)
- [Architecture](docs/ARCHITECTURE.md)

## License

[MIT](LICENSE). Bundled fonts and dependencies are listed in [LEGAL.md](LEGAL.md). Nucli is not affiliated with Anthropic, OpenAI or any other agent vendor. Agent names are trademarks of their owners.
