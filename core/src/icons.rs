use crate::theme::ItemColor;

pub const PLAY: &str = "\u{f04b}";
pub const PAUSE: &str = "\u{f04c}";
pub const BACK_5: &str = "\u{f11f9}";
pub const FORWARD_5: &str = "\u{f11f8}";
pub const SOUND: &str = "\u{f057e}";
pub const SOUND_OFF: &str = "\u{f0581}";
pub const SETTINGS: &str = "\u{eb51}";
pub const KEYBOARD: &str = "\u{f11c}";
pub const KEY_ENTER: &str = "\u{f0311}";
pub const KEY_ESC: &str = "\u{f12b7}";
pub const KEY_TAB: &str = "\u{f0312}";
pub const KEY_UP: &str = "\u{f005d}";
pub const KEY_UP_DOWN: &str = "\u{f0e79}";
pub const KEY_CMD: &str = "\u{f0633}";
pub const KEY_SHIFT: &str = "\u{f0636}";
pub const KEY_BACKSPACE: &str = "\u{f0b5c}";
pub const CLICK: &str = "\u{f0cfd}";
pub const COPY: &str = "\u{ebcc}";
pub const RUN: &str = "\u{eb2c}";
pub const OPEN: &str = "\u{f03cc}";
pub const EDIT: &str = "\u{ea73}";
pub const ATTACH: &str = "\u{f03e2}";
pub const UNDO: &str = "\u{f054c}";
pub const MARK_BOX: &str = "\u{f0763}";
pub const MARK_ARROW: &str = "\u{f005c}";
pub const MARK_PEN: &str = "\u{f0f49}";
pub const MARK_TEXT: &str = "\u{f027f}";
pub const MARK_HIDE: &str = "\u{f00b5}";
pub const CROP: &str = "\u{f019e}";
pub const REPLY: &str = "\u{ea7d}";
pub const REACT: &str = "\u{f01f5}";
pub const RESTART: &str = "\u{ead2}";
pub const CONTINUE: &str = "\u{eacf}";
pub const STOP: &str = "\u{f04d}";
pub const TABS: &str = "\u{f04e9}";
pub const ARROW_LEFT: &str = "\u{ea9b}";
pub const ARROW_RIGHT: &str = "\u{ea9c}";
pub const TRASH: &str = "\u{ea81}";
pub const QR_SCAN: &str = "\u{f0433}";
pub const CONNECT: &str = "\u{f0318}";
pub const DISCONNECT: &str = "\u{f0319}";
pub const PASTE: &str = "\u{f0192}";
pub const SEND: &str = "\u{f048a}";
pub const SEND_NOW: &str = "\u{f140b}";
pub const QUEUE: &str = "\u{f0411}";
pub const REPLACE: &str = "\u{eb3d}";
pub const REPLACE_ALL: &str = "\u{eb3c}";
pub const FOLDER: &str = "\u{e5ff}";
pub const FOLDER_OPEN: &str = "\u{e5fe}";
pub const FILE: &str = "\u{ea7b}";
pub const TERMINAL: &str = "\u{f489}";
pub const AGENT: &str = "\u{ec10}";
pub const CHAT: &str = "\u{ea6b}";
pub const NUCLEUS: &str = "\u{f0768}";
pub const MEMORY: &str = "\u{f09d1}";
pub const PLAN: &str = "\u{eab3}";
pub const NOTE: &str = "\u{eb26}";
pub const REVIEW: &str = "\u{ea64}";
pub const BRANCH: &str = "\u{e725}";
pub const COMMIT: &str = "\u{f417}";
pub const CHECK: &str = "\u{f00c}";
pub const CROSS: &str = "\u{f00d}";
pub const QUESTION: &str = "\u{f128}";
pub const CLOSE: &str = "\u{ea76}";
pub const ADD: &str = "\u{ea60}";
pub const REMOVE: &str = "\u{eb3b}";
pub const CHEVRON_DOWN: &str = "\u{eab4}";
pub const CHEVRON_LEFT: &str = "\u{eab5}";
pub const CHEVRON_RIGHT: &str = "\u{eab6}";
pub const CHEVRON_UP: &str = "\u{eab7}";
pub const HOME: &str = "\u{eb06}";
pub const PANEL: &str = "\u{ebf2}";
pub const FILES: &str = "\u{eaf0}";
pub const CHANGES: &str = "\u{eafd}";
pub const HISTORY: &str = "\u{ea82}";
pub const DOT: &str = "\u{f444}";
pub const ARROW_UP: &str = "\u{eaa1}";
pub const ARROW_DOWN: &str = "\u{ea9a}";
pub const LINK: &str = "\u{eb14}";
pub const DISCARD: &str = "\u{eae2}";
pub const MAXIMIZE: &str = "\u{eb4c}";
pub const CAPTION_MINIMIZE: &str = "\u{eaba}";
pub const CAPTION_MAXIMIZE: &str = "\u{eab9}";
pub const CAPTION_RESTORE: &str = "\u{eabb}";
pub const CAPTION_CLOSE: &str = "\u{eab8}";
pub const WINDOW: &str = "\u{eb7f}";
pub const REVEAL: &str = "\u{eaf7}";
pub const COMMAND: &str = "\u{eb63}";
pub const TAG: &str = "\u{ea66}";
pub const CLOUD: &str = "\u{ebaa}";
pub const THEME: &str = "\u{eb5c}";
pub const SPLIT: &str = "\u{eb56}";
pub const UNSPLIT: &str = "\u{f0337}";
pub const GAUGE: &str = "\u{f029a}";
pub const SKILLS: &str = "\u{eb6d}";
pub const INSTRUCTIONS: &str = "\u{eb1d}";
pub const MODEL: &str = "\u{f061a}";
pub const MCP: &str = "\u{f06a5}";
pub const CLOCK: &str = "\u{f0954}";
pub const LIMITS: &str = "\u{f051f}";
pub const UPLINK: &str = "\u{f0909}";
pub const BELL: &str = "\u{eaa2}";
pub const CODE: &str = "\u{eb0f}";
pub const EYE: &str = "\u{ea70}";
pub const EYE_CLOSED: &str = "\u{eae7}";
pub const STAR: &str = "\u{eb59}";
pub const STAR_OUTLINE: &str = "\u{ea6a}";
pub const WARNING: &str = "\u{ea6c}";
pub const OFF: &str = "\u{eabd}";
pub const INFO: &str = "\u{ea74}";
pub const TIP: &str = "\u{ea61}";
pub const IMPORTANT: &str = "\u{eb42}";
pub const CAUTION: &str = "\u{ea87}";
pub const LOCK: &str = "\u{ea75}";
pub const DEVICE: &str = "\u{f0379}";
pub const SEARCH: &str = "\u{ea6d}";
pub const FILTER: &str = "\u{eaf1}";
pub const REFRESH: &str = "\u{eb37}";
pub const COLLAPSE_ALL: &str = "\u{eac5}";
pub const EXPAND_ALL: &str = "\u{eb95}";
pub const CLEAR_ALL: &str = "\u{eabf}";
pub const ELLIPSIS: &str = "\u{ea7c}";
pub const COFFEE: &str = "\u{f0176}";
pub const COFFEE_OUTLINE: &str = "\u{f06ca}";

pub fn checkbox(on: bool) -> &'static str {
    if on { "\u{f046}" } else { "\u{f096}" }
}

pub fn secondary_click() -> String {
    if cfg!(target_os = "macos") { format!("{KEY_CMD}{CLICK}") } else { format!("ctrl {CLICK}") }
}

pub fn elsewhere(offline: bool) -> &'static str {
    if offline { DISCONNECT } else { UPLINK }
}

pub fn on(computer: &str, offline: bool) -> String {
    format!("{} {computer}", elsewhere(offline))
}

pub fn os(name: &str) -> &'static str {
    match name {
        "macos" => "\u{f0035}",
        "linux" => "\u{f033d}",
        "windows" => "\u{f05b3}",
        "ios" => "\u{f011c}",
        "android" => "\u{f0032}",
        _ => DEVICE,
    }
}

pub const SPINNER: [&str; 6] = ["\u{ee06}", "\u{ee07}", "\u{ee08}", "\u{ee09}", "\u{ee0a}", "\u{ee0b}"];

pub fn agent(command: &str) -> (&'static str, ItemColor) {
    match command {
        "claude" => ("\u{100000}", ItemColor::Orange),
        "codex" => ("\u{100001}", ItemColor::Mint),
        "gemini" => ("\u{100002}", ItemColor::Blue),
        "agy" => ("\u{100003}", ItemColor::Teal),
        "opencode" => ("\u{100004}", ItemColor::Gray),
        "pi" => ("\u{100005}", ItemColor::Purple),
        "amp" => ("\u{100006}", ItemColor::Yellow),
        "aider" => ("\u{f01a6}", ItemColor::Teal),
        "cursor-agent" => ("\u{100007}", ItemColor::Indigo),
        "goose" => ("\u{100008}", ItemColor::Brown),
        "crush" => ("\u{f004}", ItemColor::Pink),
        "qwen" => ("\u{100009}", ItemColor::Purple),
        "copilot" => ("\u{f4b8}", ItemColor::Blue),
        "droid" => ("\u{f167a}", ItemColor::Green),
        _ => (AGENT, ItemColor::Gray),
    }
}

pub fn symbol(kind: &str) -> (&'static str, ItemColor) {
    match kind {
        "class" => ("\u{eb5b}", ItemColor::Orange),
        "interface" | "implementation" => ("\u{eb61}", ItemColor::Teal),
        "type" => ("\u{ea91}", ItemColor::Teal),
        "enum" => ("\u{ea95}", ItemColor::Orange),
        "variant" => ("\u{eb5e}", ItemColor::Blue),
        "function" | "method" | "macro" => ("\u{ea8c}", ItemColor::Purple),
        "module" => ("\u{ea8b}", ItemColor::Gray),
        "constant" => ("\u{eb5d}", ItemColor::Blue),
        "field" | "property" => ("\u{eb65}", ItemColor::Blue),
        _ => ("\u{ea88}", ItemColor::Blue),
    }
}

pub fn file(name: &str) -> (&'static str, ItemColor) {
    let lower = name.to_lowercase();
    let by_name = match lower.as_str() {
        "dockerfile" | "containerfile" => Some(("\u{e650}", ItemColor::Blue)),
        "makefile" | "justfile" => Some(("\u{e673}", ItemColor::Orange)),
        "license" | "license.md" | "license.txt" | "copying" => Some(("\u{e60a}", ItemColor::Yellow)),
        ".gitignore" | ".gitattributes" | ".gitmodules" => Some(("\u{e65d}", ItemColor::Orange)),
        "package.json" | "package-lock.json" | ".npmrc" => Some(("\u{e616}", ItemColor::Red)),
        "cargo.lock" | "package.resolved" | "yarn.lock" | "pnpm-lock.yaml" | "bun.lock" | "flake.lock" => {
            Some(("\u{e672}", ItemColor::Gray))
        }
        _ => None,
    };
    if let Some(found) = by_name {
        return found;
    }
    let extension = lower.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    match extension {
        "rs" => ("\u{e68b}", ItemColor::Orange),
        "swift" => ("\u{e699}", ItemColor::Orange),
        "py" | "pyi" => ("\u{e606}", ItemColor::Blue),
        "js" | "mjs" | "cjs" => ("\u{e60c}", ItemColor::Yellow),
        "jsx" | "tsx" => ("\u{e625}", ItemColor::Teal),
        "ts" | "mts" | "cts" => ("\u{e628}", ItemColor::Blue),
        "json" | "jsonc" | "json5" => ("\u{e60b}", ItemColor::Yellow),
        "md" | "markdown" | "mdx" => ("\u{e609}", ItemColor::Blue),
        "go" => ("\u{e627}", ItemColor::Teal),
        "c" | "h" => ("\u{e649}", ItemColor::Blue),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "mm" | "m" => ("\u{e646}", ItemColor::Indigo),
        "cs" => ("\u{e648}", ItemColor::Purple),
        "java" => ("\u{e66d}", ItemColor::Red),
        "kt" | "kts" => ("\u{e634}", ItemColor::Purple),
        "rb" => ("\u{e605}", ItemColor::Red),
        "php" => ("\u{e608}", ItemColor::Indigo),
        "lua" => ("\u{e620}", ItemColor::Blue),
        "zig" => ("\u{e6a9}", ItemColor::Orange),
        "dart" => ("\u{e64c}", ItemColor::Teal),
        "scala" | "sc" => ("\u{e68e}", ItemColor::Red),
        "ex" | "exs" => ("\u{e62d}", ItemColor::Purple),
        "hs" => ("\u{e61f}", ItemColor::Purple),
        "ml" | "mli" => ("\u{e67a}", ItemColor::Orange),
        "clj" | "cljs" | "edn" => ("\u{e642}", ItemColor::Green),
        "pl" | "pm" => ("\u{e67e}", ItemColor::Blue),
        "r" => ("\u{e68a}", ItemColor::Blue),
        "jl" => ("\u{e624}", ItemColor::Purple),
        "vue" => ("\u{e6a0}", ItemColor::Green),
        "svelte" => ("\u{e697}", ItemColor::Orange),
        "html" | "htm" => ("\u{e60e}", ItemColor::Orange),
        "css" => ("\u{e614}", ItemColor::Blue),
        "scss" | "sass" => ("\u{e603}", ItemColor::Pink),
        "less" => ("\u{e60b}", ItemColor::Indigo),
        "graphql" | "gql" => ("\u{e662}", ItemColor::Pink),
        "xml" | "plist" | "xib" | "storyboard" => ("\u{e619}", ItemColor::Orange),
        "yml" | "yaml" => ("\u{e6a8}", ItemColor::Purple),
        "toml" | "ini" | "cfg" | "conf" | "env" | "properties" => ("\u{e615}", ItemColor::Gray),
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" => ("\u{e691}", ItemColor::Green),
        "sql" | "db" | "sqlite" => ("\u{e64d}", ItemColor::Yellow),
        "csv" | "tsv" => ("\u{e64a}", ItemColor::Green),
        "tex" => ("\u{e69b}", ItemColor::Teal),
        "wasm" => ("\u{e6a1}", ItemColor::Purple),
        "gradle" => ("\u{e660}", ItemColor::Teal),
        "lock" => ("\u{e672}", ItemColor::Gray),
        "svg" => ("\u{e698}", ItemColor::Yellow),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "icns" | "tif" | "tiff" | "heic" => {
            ("\u{e60d}", ItemColor::Purple)
        }
        "pdf" => ("\u{e67d}", ItemColor::Red),
        "ttf" | "otf" | "woff" | "woff2" => ("\u{e659}", ItemColor::Gray),
        "mp4" | "mov" | "mkv" | "webm" | "avi" => ("\u{e69f}", ItemColor::Pink),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" => ("\u{e638}", ItemColor::Pink),
        "zip" | "gz" | "tgz" | "xz" | "bz2" | "7z" | "rar" | "tar" | "dmg" => ("\u{e6aa}", ItemColor::Brown),
        "txt" | "log" => ("\u{e64e}", ItemColor::Gray),
        _ => ("\u{e64e}", ItemColor::Gray),
    }
}
