# Nucli

Nucli is a cross-platform terminal built for AI coding agents. It runs on macOS, Linux and Windows. It is AI-first but it is **not a harness**: it never wraps, proxies or re-implements an agent. It launches whatever CLI the user configures (Claude Code with different profiles, Codex, pi, opencode, …) inside a real terminal, and gives it a project-oriented UI.

The terminal is the editor: Nucli organizes agents by project, shows their status, and lets the user read, review and touch up the files they change without leaving the window.

The full behavior is specified in `docs/SPEC.md`. Keep it in sync with the code.

## Product rules

- **Terminology**: a **project** is one folder (fixed path) with any number of tabs and a terminal panel. A **tab** runs an agent or a shell. A **workspace** is a named window with its own projects (e.g. Personal, Work); one window = one workspace.
- **The network is the core idea.** All computers and phones of the user form one network over Uplink, without a server or a main computer: a device is added once and every computer knows it. A role says what a device does in it: control the others, be controlled, both, or only watch. A phone is never controlled.
- **Everything works over the network** (mandatory for every feature, see Network rule).
- **Nucleus**: each workspace has one Nucleus, an agent (any CLI) that drives the workspace's agents through the `nucli` command. The window switches between normal mode and Nucleus mode, where the Nucleus chat (built from the agent's transcript, typed into the real CLI, so it stays a terminal, not a harness) fills the window, and the Nucleus decides which notes appear beside it: the plan, a task per agent with its live status, a project's changes, sticky notes and reviews. The user folds, moves and removes them.
- **Chat view**: agent tabs whose transcript Nucli reads show it as a chat with Nucli's own input, typed into the real CLI, which keeps running in its terminal under the chat. The agent's questions, read from its screen, show as cards whose options the user clicks or answers with the keys. The whole terminal is one key away.
- **A project is optional**: with nothing selected, tabs and terminals run in the home folder and list below the projects with no header. Running ones can move in and out of projects.
- **Docks around the viewport**: views (Projects, Agents, History, Files, Search, Changes, History of commits) sit in tabbed panels, and panels sit in docks on any side of the viewport (left, right, top, bottom), stacked or side by side. Views move by drag and drop. By default the left dock holds Projects, Agents and History, and the right dock holds Files, Search, Changes and History of commits. The terminal panel always stays under the viewport.
- **Projects of other computers**: a workspace is a bundle of projects. A project that is open and shared on one computer also opens in a workspace of another one, beside the local ones, and everything in it runs on its computer. From afar nothing else opens: no folders are browsed there, and Nucli never brings a project over by itself. Any agent starts and steers agents, runs commands and copies files on any computer with `nucli`, and a task moves to another computer with everything it needs. What an agent asks and reports belongs to the workspace that started it, not to the computer it runs on.
- **Remote workspaces are windows**: each workspace of another computer also opens in its own window, a full duplicate of it, its Nucleus included: projects, tabs, terminals, files, changes and history work as they do locally, and everything is done by that computer.
- A project path **never follows a shell's cwd**.
- **Remember everything**: the app recalls the user's last choice so a repeated action is one keystroke (`⌘T` reopens the last shell, `⇧⌘T` the last agent; hold either to choose).
- **Every command is in the command palette.** macOS also gets a native menu bar; Linux and Windows get the same menus in the title bar.
- **Settings are files**: `settings.json` and `keybindings.json`, opened in Nucli's own file view and reloaded live. The settings page edits the same `settings.json`.
- Every panel collapses to a strip of titles or glyphs; only the main viewport cannot.
- Keybindings: see `docs/KEYBINDINGS.md`. Keep it updated when shortcuts change.

## Network rule (mandatory)

Whoever works on a feature also makes it work fully over the network, in the same task. A feature that works only on the own computer is not finished. Before a feature is done, check it in each of these places:

1. **A project of another computer** in a local workspace: read and write through `Backend` or a request to the owner, never straight from the disk. `Project::away` and `place::is_away` tell such a project.
2. **The window of another computer's workspace**, as a device that controls and as one that only watches: a watching device sees it and changes nothing.
3. **Through a third computer**: the workspace of B that holds a project of C, opened on A (`uplink/relay.rs`). C can be A.
4. **The phone**, when the feature shows or changes something a phone can show.
5. **`nucli` for a tab on another computer**, when the feature adds or changes a command.
6. **Offline and older**: a computer that is off, comes back or runs an older Nucli gives a clear reason. Nothing is lost silently, and nothing waits forever.

The computer that owns the files or the tab checks every right itself: shared, role, path. A message a peer may not know gets a new number of `protocol::PROTOCOL` and an answer for older peers. `src/uplink/paired.rs` holds the tests with a second computer: add one for each new request. `src/uplink/twins.rs` runs every command, menu row, question about a project, Board action and `nucli` command here and on other computers and compares what they do: a new one is taken in by itself or fails until it has a sample, and one that has to differ goes into its list `KNOWN` with the reason. When a part cannot work over the network, say so in the interface and in `docs/SPEC.md`, with the reason.

## Look

- Square corners everywhere. No rounded rectangles, shadows, blur, glass or gradients.
- One monospace font for the whole UI: the bundled Maple Mono NF. Terminals and the file view default to it; the user can pick any installed font for them. Icons are Maple Mono NF's Nerd Font glyphs, never images.
- Flat panes separated by 1px rules. Dense rows on a character grid.
- Tabs are a glyph and a name (Files, Changes, History); the active tab, the selected row and mode labels are inverted blocks.
- All colors come from the active theme. Retro, terminal-native feel: block cursor, character spinners, key hints and buttons drawn with Nerd Font glyphs, never bracketed labels.

## Tech

- Rust (edition 2024) and GPUI. Cargo workspace: the desktop app at the root, `core/` (`nucli-core`), the code shared with the mobile app, `grammars/` (`nucli-grammars`), the tree-sitter grammars, and `mobile/` (`nucli-uplink`), the remote control app for iOS. Build: `cargo build`; run: `cargo run`; test: `cargo test --workspace`. A debug build is the development variant: it is called "Nucli Dev" and uses its own config, data and cache folders, so it is safe to run next to an installed Nucli.
- Terminal: `alacritty_terminal` for emulation, `portable-pty` for the pseudo terminal.
- Git: shell out to `git`. File watching: `notify`. Syntax highlighting: tree-sitter.
- Persistence: JSON files in the platform's config and data folders (see `docs/SPEC.md`).
- Packaging: `scripts/package.sh [target]` builds the release archive for a platform into `dist/` (`.dmg`, `.tar.gz`, `.zip`), and on Windows also a setup `.exe` made with Inno Setup from `scripts/nucli.iss`. On Windows it ships `nucli.exe` as a small loader with the app in `nucli.dll` and each grammar in `grammars/<name>.dll` (`docs/ARCHITECTURE.md`, Windows package). `scripts/icon.py` regenerates the app icons except `Assets.car`, which Xcode's `actool` compiles from `assets/icon/AppIcon.icon`. CI builds macOS, Linux and Windows (`.github/workflows/build.yml`).
- Mobile: `scripts/mobile.sh [simulator|device]` builds `Nucli Uplink.app` with the icon compiled from `assets/icon/AppIcon.icon`. For the simulator (default), `SIMULATOR=<udid>` installs and launches it there. For a device it signs with the Xcode provisioning profile of `BUNDLE_ID`, and `DEVICE=<id>` installs it; the steps for users are in `mobile/README.md`. On a desktop target `cargo run -p nucli-uplink` opens the same app in a phone-sized window.
- Architecture and file map: `docs/ARCHITECTURE.md`.

## Code rules

- English only everywhere.
- No code comments. Explanations go into `docs/` or the commit message.
- Match the surrounding code: small files, plain structs, no speculative abstractions.
- `cargo fmt` and `cargo clippy` clean.
- UI on the main thread. Git, file I/O and process inspection on the background executor, results applied on the main thread.
- Platform differences live behind `cfg` in the smallest possible function, never as parallel copies of a feature.
- Prefer GPUI and std features over custom code, and existing dependencies over new ones.
- Conventional Commits, one logical change per commit.
- Agents build in the shared `target/` folder. An agent that needs its own target folder deletes it when its task ends.
- Knowledge about how the app works goes to `docs/`: what, why, and gotchas. Describe the current state only, no history.

## Legal (mandatory)

`LEGAL.md` must always be followed. **Before** any change with possible legal impact (adding or upgrading a dependency, bundling fonts, icons, images, sounds or color schemes, copying code or assets from elsewhere, adding telemetry or network calls, changing the license) update `LEGAL.md` first and verify the license is compatible. If unsure, stop and ask.
