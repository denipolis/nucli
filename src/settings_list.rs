use gpui::App;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::icons;
use crate::settings::{self, Feature, Layer};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    #[default]
    General,
    Appearance,
    Window,
    Notifications,
    Keybindings,
    Uplink,
    Agents,
    Chat,
    Nucleus,
    Limits,
    Terminal,
    FileView,
    Files,
    Git,
    Chips,
}

pub const PAGES: [(&str, &[Page]); 3] = [
    ("App", &[Page::General, Page::Appearance, Page::Window, Page::Notifications, Page::Keybindings, Page::Uplink]),
    ("Agents", &[Page::Agents, Page::Chat, Page::Nucleus, Page::Limits]),
    ("Tools", &[Page::Terminal, Page::FileView, Page::Files, Page::Git, Page::Chips]),
];

impl Page {
    pub fn all() -> impl Iterator<Item = Page> {
        PAGES.iter().flat_map(|(_, pages)| pages.iter().copied()).filter(|page| page.exists())
    }

    pub fn title(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Appearance => "Appearance",
            Page::Window => "Window and tabs",
            Page::Notifications => "Notifications",
            Page::Keybindings => "Keybindings",
            Page::Uplink => "Uplink",
            Page::Agents => "Agents",
            Page::Chat => "Chat",
            Page::Nucleus => "Nucleus",
            Page::Limits => "Usage limits",
            Page::Terminal => "Terminal",
            Page::FileView => "File view",
            Page::Files => "Files and search",
            Page::Git => "Git and worktrees",
            Page::Chips => "Status chips",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Page::General => icons::SETTINGS,
            Page::Appearance => icons::THEME,
            Page::Window => icons::WINDOW,
            Page::Notifications => icons::BELL,
            Page::Keybindings => icons::KEYBOARD,
            Page::Uplink => icons::UPLINK,
            Page::Agents => icons::AGENT,
            Page::Chat => icons::CHAT,
            Page::Nucleus => icons::NUCLEUS,
            Page::Limits => icons::LIMITS,
            Page::Terminal => icons::TERMINAL,
            Page::FileView => icons::FILE,
            Page::Files => icons::FOLDER,
            Page::Git => icons::BRANCH,
            Page::Chips => icons::GAUGE,
        }
    }

    pub fn settings(self) -> impl Iterator<Item = &'static Setting> {
        SETTINGS.iter().filter(move |setting| setting.page == self && setting.shown)
    }

    fn exists(self) -> bool {
        self == Page::Keybindings || self.settings().next().is_some()
    }

    pub fn differs(self) -> bool {
        self.settings().any(Setting::per_workspace)
    }
}

#[derive(Clone, Copy)]
pub enum Control {
    Switch,
    Choice(&'static [(&'static str, &'static str)]),
    Number { min: f64, max: f64, step: f64 },
    Text(&'static str),
    Model(&'static str),
    Select(fn(&App) -> Vec<(String, Value)>),
    Font,
    List(&'static str),
    Custom,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    General,
    Workspace,
    Beside,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reach {
    Whole,
    Part,
    None,
}

pub struct Setting {
    pub key: &'static str,
    pub page: Page,
    pub group: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    pub help: &'static str,
    pub words: &'static str,
    pub unit: &'static str,
    pub zero: &'static str,
    pub control: Control,
    pub scope: Scope,
    pub per_project: bool,
    pub shown: bool,
}

impl Setting {
    const fn new(page: Page, group: &'static str, key: &'static str, name: &'static str, control: Control) -> Setting {
        Setting {
            key,
            page,
            group,
            name,
            note: "",
            help: "",
            words: "",
            unit: "",
            zero: "",
            control,
            scope: Scope::General,
            per_project: false,
            shown: true,
        }
    }

    const fn note(self, note: &'static str) -> Setting {
        Setting { note, ..self }
    }

    const fn help(self, help: &'static str) -> Setting {
        Setting { help, ..self }
    }

    const fn words(self, words: &'static str) -> Setting {
        Setting { words, ..self }
    }

    const fn unit(self, unit: &'static str) -> Setting {
        Setting { unit, ..self }
    }

    const fn zero(self, zero: &'static str) -> Setting {
        Setting { zero, ..self }
    }

    const fn scope(self, scope: Scope) -> Setting {
        Setting { scope, ..self }
    }

    const fn per_project(self) -> Setting {
        Setting { per_project: true, ..self.scope(Scope::Workspace) }
    }

    const fn only(self, shown: bool) -> Setting {
        Setting { shown, ..self }
    }

    pub fn path(&self) -> Vec<&'static str> {
        self.key.split('.').collect()
    }

    pub fn per_workspace(&self) -> bool {
        self.scope != Scope::General
    }

    pub fn value(&self, workspace: Option<&str>, cx: &App) -> Value {
        settings::value(workspace, &self.path(), cx)
    }

    pub fn changed(&self, workspace: Option<&str>, cx: &App) -> bool {
        !matches!(self.key, "agents" | "shells")
            && (workspace.is_none() || self.per_workspace())
            && settings::is_set(workspace, &self.path(), cx)
    }

    pub fn show(&self, value: &Value, cx: &App) -> String {
        match (self.control, value) {
            (Control::Custom, Value::String(id)) if matches!(self.key, "theme_dark" | "theme_light") => {
                crate::theme::name(id, crate::theme::custom(cx)).to_string()
            }
            (Control::Custom, Value::Null) if self.key == "accent" => "Theme".into(),
            (_, Value::Bool(on)) => if *on { "On" } else { "Off" }.into(),
            (Control::Choice(choices), Value::String(value)) => {
                choices.iter().find(|(_, known)| known == value).map_or(value.as_str(), |(label, _)| label).into()
            }
            (Control::Select(options), value) => options(cx)
                .into_iter()
                .find(|(_, known)| known == value)
                .map(|(label, _)| label)
                .unwrap_or_else(|| value.as_str().unwrap_or_default().into()),
            (Control::Font, Value::Null) => "As terminal".into(),
            (Control::List(_), Value::Array(items)) => list_text(items),
            (Control::Text(placeholder) | Control::Model(placeholder), Value::Null) => placeholder.into(),
            (Control::Text(placeholder) | Control::Model(placeholder), Value::String(value))
                if value.trim().is_empty() =>
            {
                placeholder.into()
            }
            (_, Value::String(value)) => value.clone(),
            (_, Value::Number(number)) => match number.as_f64().unwrap_or_default() {
                0.0 if !self.zero.is_empty() => self.zero.into(),
                number if matches!(self.unit, "" | "%") => number_text(number) + self.unit,
                number => format!("{} {}", number_text(number), self.unit),
            },
            _ => String::new(),
        }
    }

    pub fn choices(&self) -> String {
        match self.control {
            Control::Choice(choices) => choices.iter().map(|(label, _)| *label).collect::<Vec<_>>().join(" "),
            _ => String::new(),
        }
    }

    pub fn matches(&self, query: &str) -> bool {
        let choices = self.choices();
        found(&[self.name, self.group, self.note, self.help, self.words, self.key, &choices].join(" "), query)
    }
}

const FILLER: [&str; 17] =
    ["a", "an", "the", "my", "to", "of", "i", "how", "do", "is", "it", "change", "set", "make", "turn", "can", "be"];

pub fn terms(query: &str) -> Vec<String> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let meant: Vec<String> = words.iter().filter(|word| !FILLER.contains(&word.as_str())).cloned().collect();
    if meant.is_empty() { words } else { meant }
}

pub fn spot(text: &str, term: &str) -> Option<std::ops::Range<usize>> {
    let lower = text.to_ascii_lowercase();
    let single = term.strip_suffix('s').filter(|single| single.len() > 2);
    std::iter::once(term).chain(single).find_map(|term| {
        lower
            .match_indices(term)
            .find(|(at, _)| !lower[..*at].chars().next_back().is_some_and(char::is_alphanumeric))
            .map(|(at, found)| at..at + found.len())
    })
}

pub fn found(text: &str, query: &str) -> bool {
    terms(query).iter().all(|term| spot(text, term).is_some())
}

pub fn number_text(number: f64) -> String {
    format!("{}", (number * 1000.0).round() / 1000.0)
}

pub fn list_text(items: &[Value]) -> String {
    items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
}

pub fn find(key: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|setting| setting.key == key)
}

pub fn reach(path: &str, layer: Layer) -> Reach {
    let own = |setting: &&Setting| match layer {
        Layer::Workspace => setting.scope == Scope::Workspace,
        Layer::Project => setting.per_project,
    };
    let mut keys = SETTINGS.iter().filter(own).map(|setting| setting.key);
    if keys.clone().any(|key| key == path) {
        Reach::Whole
    } else if keys.any(|key| key.strip_prefix(path).is_some_and(|rest| rest.starts_with('.'))) {
        Reach::Part
    } else {
        Reach::None
    }
}

fn agents(first: &str, cx: &App) -> Vec<(String, Value)> {
    let profiles = settings::get(cx).offered();
    std::iter::once((first.to_string(), Value::Null))
        .chain(profiles.map(|profile| (profile.name.clone(), Value::String(profile.id.clone()))))
        .collect()
}

fn sizes(_: &App) -> Vec<(String, Value)> {
    std::iter::once(("As terminal".to_string(), Value::Null))
        .chain((9..=24).map(|size| (size.to_string(), Value::from(size as f64))))
        .collect()
}

fn shells(cx: &App) -> Vec<(String, Value)> {
    let shells = &settings::get(cx).shells;
    std::iter::once(("Last used".to_string(), Value::Null))
        .chain(shells.iter().map(|shell| (shell.name.clone(), Value::String(shell.name.clone()))))
        .collect()
}

const THEME: &str =
    "colors colour palette custom import folder vitesse amber phosphor dark light skin look background style";

const fn feature(group: &'static str, feature: Feature, name: &'static str) -> Setting {
    Setting::new(Page::Nucleus, group, feature.path(), name, Control::Switch).scope(Scope::Workspace)
}

const fn chat(group: &'static str, key: &'static str, name: &'static str, control: Control) -> Setting {
    Setting::new(Page::Chat, group, key, name, control).scope(Scope::Workspace)
}

const SEND: &[(&str, &str)] = if cfg!(target_os = "macos") {
    &[("Enter", "enter"), ("Cmd Enter", "modifier_enter")]
} else {
    &[("Enter", "enter"), ("Ctrl Enter", "modifier_enter")]
};
const SEND_NOTE: &str = "Shift Enter always starts a new line";

const BADGE: &str = if cfg!(target_os = "macos") { "Count on the Dock icon" } else { "Count in the window title" };

const fn alert(key: &'static str, name: &'static str) -> Setting {
    Setting::new(
        Page::Notifications,
        "Tell me when",
        key,
        name,
        Control::Choice(&[("Off", "off"), ("Banner", "silent"), ("Banner and sound", "sound")]),
    )
    .words("banner sound notify silent")
    .scope(Scope::Workspace)
}

pub static SETTINGS: &[Setting] = &[
    Setting::new(Page::General, "Start", "restore_tabs", "Reopen tabs", Control::Switch)
        .note("With their agent conversations")
        .words("restore session startup launch open again remember")
        .scope(Scope::Workspace),
    Setting::new(Page::General, "Start", "continue_after_restart", "Continue cut work", Control::Switch)
        .note("After a restart, or an error of the network")
        .help("When Nucli quits, restarts or updates while an agent works, it types a message into its tab after the start, so the agent continues. It does the same a minute after an error of the network or the server cut a turn, and again after longer pauses while the error stays.")
        .words("resume restart update error network offline server retry interrupted agent turn go on auto")
        .scope(Scope::Workspace),
    Setting::new(
        Page::General,
        "Start",
        "start_mode",
        "Windows open in",
        Control::Choice(&[("Last used", "last"), ("Direct", "direct"), ("Nucleus", "nucleus")]),
    )
    .words("startup launch mode begin chat normal")
    .scope(Scope::Workspace),
    Setting::new(
        Page::General,
        "Quit and sleep",
        "confirm_quit",
        "Ask before quitting",
        Control::Choice(&[("Never", "never"), ("Agents work", "working"), ("Always", "always")]),
    )
    .note("Unsaved files always ask")
    .help("Agents work asks only while an agent is in the middle of its work, also before a restart. Tabs come back at the next start, but the work of the moment stops.")
    .words("exit close confirm warn prompt accident"),
    Setting::new(Page::General, "Quit and sleep", "awake_while_working", "Awake while agents work", Control::Switch)
        .note("The screen may still turn off")
        .help("The computer does not fall asleep by itself while an agent works in any window. Closing the lid still puts it to sleep. An agent that another computer started here keeps it awake in any case.")
        .words("sleep caffeinate power energy battery keep"),
    Setting::new(
        Page::General,
        "Updates",
        "auto_update",
        "New versions",
        Control::Choice(&[("Ignore", "off"), ("Tell me", "notify"), ("Install", "install")]),
    )
    .note("Install waits for the next start")
    .help("Nucli asks GitHub for a new release at launch and every 4 hours. Tell me shows a button in the title bar. Install downloads the release and puts it in place at the next start.")
    .words("auto update upgrade release download install"),
    Setting::new(
        Page::Appearance,
        "Theme",
        "appearance",
        "Mode",
        Control::Choice(&[("System", "system"), ("Light", "light"), ("Dark", "dark")]),
    )
    .note("System follows the computer")
    .words("appearance night dark light day color scheme")
    .scope(Scope::Workspace),
    Setting::new(Page::Appearance, "Theme", "theme", "Theme", Control::Custom).only(false).scope(Scope::Workspace),
    Setting::new(Page::Appearance, "Theme", "theme_dark", "Dark theme", Control::Custom)
        .words(THEME)
        .scope(Scope::Workspace),
    Setting::new(Page::Appearance, "Theme", "theme_light", "Light theme", Control::Custom)
        .words(THEME)
        .scope(Scope::Workspace),
    Setting::new(Page::Appearance, "Color", "accent", "Accent", Control::Custom)
        .help("Any color works. It is made lighter or darker until it is readable on the theme.")
        .words("color colour highlight selection cursor hex blue green red")
        .scope(Scope::Workspace),
    Setting::new(Page::Appearance, "Color", "titlebar_color", "Color the title bar", Control::Switch)
        .note("Tells windows apart at a glance")
        .words("accent tint window header colour")
        .scope(Scope::Workspace),
    Setting::new(Page::Appearance, "Color", "high_contrast", "Stronger grays", Control::Switch)
        .note("For notes, hints and borders")
        .words("contrast readable faint dim muted grey accessibility borders")
        .scope(Scope::Workspace),
    Setting::new(
        Page::Appearance,
        "Color",
        "pane_dim",
        "Dim unfocused panes",
        Control::Number { min: 0.0, max: settings::MAX_DIM as f64, step: 5.0 },
    )
    .unit("%")
    .zero("Off")
    .words("split inactive opacity fade focus"),
    Setting::new(
        Page::Appearance,
        "Text",
        "ui_font_size",
        "Interface size",
        Control::Number { min: 8.0, max: 24.0, step: 1.0 },
    )
    .words("font zoom scale text bigger smaller larger size")
    .scope(Scope::Workspace),
    Setting::new(
        Page::Appearance,
        "Text",
        "density",
        "Row height",
        Control::Choice(&[("Compact", "compact"), ("Normal", "normal"), ("Roomy", "roomy")]),
    )
    .note("Lists, menus and settings")
    .words("density spacing dense tight comfortable line height padding")
    .scope(Scope::Workspace),
    Setting::new(Page::Appearance, "Motion", "reduce_motion", "Reduce motion", Control::Switch)
        .note("Still spinners and a steady cursor")
        .words("animation spinner blink accessibility calm"),
    Setting::new(Page::Window, "Title bar", "titlebar_hidden", "Title bar shows", Control::Custom)
        .help("Its shortcut and command keep working while it is hidden.")
        .words("hide status mode switch usage keep awake cup button header"),
    Setting::new(Page::Window, "New tabs", "tabs.default_shell", "New shell starts", Control::Select(shells))
        .help("What the new shell shortcut and a new terminal open. Hold the shortcut to choose another one.")
        .words("default shell terminal zsh bash fish last used")
        .scope(Scope::Workspace),
    Setting::new(
        Page::Window,
        "New tabs",
        "tabs.position",
        "New tab goes",
        Control::Choice(&[("At the end", "end"), ("After the current", "next")]),
    )
    .words("position order place next"),
    Setting::new(
        Page::Window,
        "New tabs",
        "tabs.hold_ms",
        "Hold to choose",
        Control::Number { min: 50.0, max: 1000.0, step: 50.0 },
    )
    .unit("ms")
    .note("For the new tab shortcuts")
    .help("How long to hold the new tab, new agent or new shell shortcut until the list to choose from shows.")
    .words("shortcut key press delay picker long"),
    Setting::new(
        Page::Window,
        "Closing tabs",
        "tabs.close_on_exit",
        "Close when it ends",
        Control::Choice(&[("If no error", "success"), ("Always", "always"), ("Never", "never")]),
    )
    .note("The program in the tab")
    .help("If no error keeps the tab of a program that fails. Always still keeps one that fails within 3 seconds, so its message can be read.")
    .words("exit finish quit close tab terminal error code")
    .scope(Scope::Workspace),
    Setting::new(
        Page::Window,
        "Closing tabs",
        "tabs.confirm_close",
        "Ask before closing",
        Control::Choice(&[("Agents", "agents"), ("Any program", "programs"), ("Never", "never")]),
    )
    .note("When it still runs in the tab")
    .help("Also for a project, whose tabs all close with it. An idle shell never asks.")
    .words("confirm warn prompt running accident"),
    Setting::new(
        Page::Window,
        "Focus",
        "tabs.project_click",
        "Click on a project",
        Control::Choice(&[("Overview", "overview"), ("Last tab", "last_tab")]),
    )
    .note("A second click shows the overview")
    .words("open project select sidebar"),
    Setting::new(Page::Window, "Focus", "focus_follows_mouse", "Focus follows the mouse", Control::Switch)
        .note("Pointing at a pane focuses it")
        .words("hover split pane pointer"),
    Setting::new(Page::Notifications, "", "notifications", "Notifications", Control::Switch)
        .note("When an agent finishes or waits")
        .help("Nucli notifies you while the agent's tab is hidden. A project's or tab's own menu can mute it.")
        .words("notify alert banner mute sound popup done ping disturb quiet")
        .scope(Scope::Beside),
    Setting::new(
        Page::Notifications,
        "",
        "notify.when",
        "Show when",
        Control::Choice(&[("The tab is hidden", "tab_hidden"), ("You use another app", "app_hidden")]),
    )
    .help("A tab you look at never notifies. You use another app: nothing shows while a Nucli window is in front.")
    .words("background focus hidden visible foreground")
    .scope(Scope::Workspace),
    Setting::new(Page::Notifications, "", "notify.text", "Show the text", Control::Switch)
        .note("Off: only what happened and where")
        .help("Off hides questions, names of ideas and messages of programs, for example while you share your screen.")
        .words("privacy preview message content hide screen sharing")
        .scope(Scope::Workspace),
    Setting::new(
        Page::Notifications,
        "",
        "notify.min_work_seconds",
        "Shortest work",
        Control::Number { min: 0.0, max: 3600.0, step: 5.0 },
    )
    .unit("sec")
    .zero("Any")
    .note("Quicker turns finish silently")
    .help("Counts from the last time the agent started to work. The tab is still marked.")
    .words("minimum long duration time short finish seconds"),
    Setting::new(Page::Notifications, "", "notify.badge", BADGE, Control::Switch)
        .note("Tabs that need you")
        .words("dock badge icon count number title unread"),
    alert("notify.events.waiting", "Agent waits for you").note("Question, permission or blocker").words("input answer ask banner sound silent"),
    alert("notify.events.finished", "Agent finishes").words("done complete turn idea banner sound silent"),
    alert("notify.events.failed", "Agent fails").note("An error cuts its turn or ends its program").words("crash exit error stop banner sound silent"),
    alert("notify.events.limited", "Usage limit is hit").words("quota rate banner sound silent"),
    alert("notify.events.review", "Work is ready for review").note("From the Nucleus or nucli review"),
    alert("notify.events.reply", "Nucleus replies").note("To a message you typed").help("Paired phones follow this switch.").words("answer chat banner sound silent"),
    alert("notify.events.bell", "Program rings the bell").words("beep terminal banner sound silent"),
    alert("notify.events.program", "Program sends its own").note("With the escape codes OSC 9 and 777").words("terminal osc script banner sound silent"),
    Setting::new(Page::Uplink, "", "uplink.enabled", "Uplink", Control::Switch)
        .words("remote phone pair devices network mobile iphone share computer connect"),
    Setting::new(Page::Uplink, "This computer", "uplink.name", "Name", Control::Text("This computer's name"))
        .note("How your other devices list it")
        .words("device host"),
    Setting::new(Page::Uplink, "This computer", "uplink.share", "Share tabs", Control::Switch)
        .words("default remote")
        .scope(Scope::Beside),
    Setting::new(Page::Uplink, "This computer", "uplink.agents", "Agents from other computers", Control::Switch)
        .note("They start agents and run commands here")
        .help("Off: agents of your other computers cannot work here. You still can.")
        .words("remote nucleus run network"),
    Setting::new(Page::Uplink, "This computer", "uplink.standby", "Keep copies of tasks", Control::Switch)
        .note("Of agents on your other computers")
        .help("A task goes on from its copy when its computer is off. At most 30 copies of 100 MB each.")
        .words("backup standby move hand over offline network"),
    Setting::new(
        Page::Uplink,
        "This computer",
        "uplink.port",
        "Port",
        Control::Number { min: 1024.0, max: 65535.0, step: 1.0 },
    )
    .words("tcp listen"),
    Setting::new(Page::Uplink, "Networks", "uplink.excluded_networks", "Networks", Control::Custom)
        .words("address interface wifi vpn hide exclude workspace share work company secret project private"),
    Setting::new(
        Page::Agents,
        "New agent",
        "tabs.default_agent",
        "Default agent",
        Control::Select(|cx| agents("Last used", cx)),
    )
    .note("What New agent starts")
    .words("tab favorite star")
    .per_project(),
    Setting::new(Page::Agents, "Agents", "hidden_agents", "Offered agents", Control::Custom)
        .words("off hide pickers")
        .scope(Scope::Workspace),
    Setting::new(Page::Agents, "Agents", "agents", "Agents", Control::Custom)
        .words("profiles name executable program arguments model effort permissions environment variables config folder account detect rename color claude codex prompt cache time ttl heartbeat ping cost price tokens saving"),
    chat("Agent tabs", "agent_chat", "Show agents as chat", Control::Switch)
        .note("For new tabs. Off opens the terminal")
        .help("Agent tabs open as a chat with Nucli's own input. The agent's terminal runs under it and is one key away.")
        .words("terminal view bubbles messages conversation"),
    chat("Agent tabs", "chat.visuals", "Charts and diagrams", Control::Switch)
        .note("Tells new agents they can draw them")
        .help("Adds one line to an agent's start that names the help page about charts, diagrams, tables and images.")
        .words("visualization picture image table mockup system prompt"),
    chat("Writing", "chat.send", "Send with", Control::Choice(SEND))
        .note(SEND_NOTE)
        .words("enter return newline line key submit shortcut"),
    chat("Writing", "chat.input_lines", "Input grows to", Control::Number { min: 2.0, max: 40.0, step: 1.0 })
        .unit("lines")
        .note("Then it scrolls")
        .words("height box composer tall"),
    chat("Writing", "chat.cache_warning", "Warn of costly messages", Control::Switch)
        .note("A long conversation after a long pause")
        .help("After a pause the provider forgets the conversation, so the next message pays for all of it again. Nucli then asks whether to send it.")
        .words("cache expired uncached tokens price expensive"),
    chat(
        "Look",
        "chat.width",
        "Width",
        Control::Choice(&[("Narrow", "narrow"), ("Normal", "normal"), ("Wide", "wide"), ("Full", "full")]),
    )
    .words("column size margin"),
    chat("Look", "chat.text_size", "Text size", Control::Number { min: 70.0, max: 200.0, step: 5.0 })
        .unit("%")
        .note("Of the interface size")
        .words("font zoom scale bigger smaller larger"),
    chat("Look", "chat.times", "Time beside each message", Control::Switch).words("clock date timestamp when"),
    chat("Look", "chat.pinned_prompt", "Your message stays on top", Control::Switch)
        .note("While you scroll through its answer")
        .words("sticky pinned prompt header"),
    chat("Look", "chat.edited_files", "List of edited files", Control::Switch)
        .note("Above the input").words("changes diff list strip"),
    chat(
        "Long content",
        "chat.tool_runs",
        "Tool runs start",
        Control::Choice(&[("Folded", "folded"), ("Open", "open")]),
    )
    .note("The commands and edits of an agent")
    .words("collapse expand calls verbose"),
    chat("Long content", "chat.fold_lines", "Fold messages after", Control::Number { min: 0.0, max: 200.0, step: 2.0 })
        .unit("lines")
        .zero("Never")
        .note("Yours, and the output of commands")
        .words("collapse long more lines"),
    chat("Long content", "chat.diff_lines", "Lines of an edit", Control::Number { min: 0.0, max: 200.0, step: 2.0 })
        .unit("lines")
        .zero("Nothing")
        .note("A click on the edit shows the rest")
        .words("diff changes collapse"),
    Setting::new(Page::Nucleus, "The Nucleus", "nucleus.enabled", "Turned on", Control::Switch)
        .note("Off stops it now and keeps it stopped")
        .help("Its conversation, ideas and notes stay. Only you turn it on again.")
        .words("off stop disable enable")
        .scope(Scope::Workspace),
    Setting::new(
        Page::Nucleus,
        "The Nucleus",
        "nucleus.profile",
        "Runs on",
        Control::Select(|cx| agents("Asked at its first start", cx)),
    )
    .note("From its next start")
    .help("The agent program the Nucleus runs on. A workspace remembers the last one it used.")
    .words("agent profile program choose")
    .scope(Scope::Beside),
    Setting::new(Page::Nucleus, "The Nucleus", "nucleus.model", "Model", Control::Model("The CLI's choice"))
        .note("From its next start")
        .words("opus sonnet")
        .scope(Scope::Workspace),
    Setting::new(Page::Nucleus, "The Nucleus", "nucleus.heartbeat", "Keep the chat cached", Control::Switch)
        .note("Pays if you return within 4 hours")
        .help("After an hour Claude Code stores this chat again, at twice the price of new input. A ping is a small paid request that keeps it cached. Only for chats over 80k tokens. The cache time on the Agents page is for the agents the Nucleus starts, not for this chat.")
        .words("prompt cache ttl heartbeat ping cost price tokens saving")
        .scope(Scope::Workspace),
    Setting::new(Page::Nucleus, "The Nucleus", "nucleus.prompt", "Your instructions", Control::Custom)
        .words("prompt rules")
        .scope(Scope::Workspace),
    Setting::new(
        Page::Nucleus,
        "The Nucleus",
        "nucleus.max_agents",
        "Agents at the same time",
        Control::Number { min: 0.0, max: 100.0, step: 1.0 },
    )
    .zero("No limit")
    .note("When full, new tasks wait")
    .help("Counts the open tabs of agents that report to the Nucleus. At the limit it cannot start another one until a tab closes. Agents that already run are never stopped, and yours do not count.")
    .words("maximum parallel limit concurrent many")
    .scope(Scope::Workspace),
    Setting::new(Page::Nucleus, "Agents it may start", "nucleus.agents", "Agents it may start", Control::Custom)
        .words("allowed profiles default star favorite")
        .scope(Scope::Workspace),
    Setting::new(Page::Nucleus, "Agents it may start", "nucleus.default_agent", "Default agent", Control::Custom)
        .words("star favorite")
        .scope(Scope::Workspace),
    Setting::new(Page::Nucleus, "Agents it may start", "nucleus.models", "Models it may use", Control::Custom)
        .words("opus sonnet")
        .scope(Scope::Workspace),
    feature("Decides alone", Feature::AnswerQuestions, "Routine questions")
        .note("Approach, commits, one-time permissions")
        .help("Off: it brings every question of an agent to you."),
    feature("Decides alone", Feature::DecideUnanswered, "Unanswered questions")
        .note("It decides when you do not answer")
        .help("Off: an agent's question waits until you answer it. What widens an agent's permissions always waits for you."),
    Setting::new(
        Page::Nucleus,
        "Decides alone",
        "nucleus.decide_minutes",
        "Your time to answer",
        Control::Number { min: 0.5, max: 120.0, step: 0.5 },
    )
    .unit("min")
    .note("Then it picks the safest option")
    .words("wait time delay minutes seconds unanswered")
    .scope(Scope::Workspace),
    feature("Decides alone", Feature::OpenProjects, "Add projects").note("When a task needs a folder"),
    feature("Decides alone", Feature::Worktrees, "Use worktrees")
        .note("For agents in the same repository")
        .words("git"),
    feature("Decides alone", Feature::Land, "Land branches")
        .note("Onto the project's branch, never push")
        .words("git merge rebase"),
    feature("Decides alone", Feature::CloseFinished, "Close finished agents")
        .note("Once their work is reported"),
    feature("Decides alone", Feature::VerifyChecks, "Verify your checks")
        .note("Before an item you tick counts as done"),
    feature("Shows you", Feature::Plan, "Plan").note("The work as ideas beside the chat"),
    feature("Shows you", Feature::TaskNotes, "Task ideas").note("One per agent, with its live status"),
    feature("Shows you", Feature::Reviews, "Reviews").note("A card with the changes when work is ready"),
    Setting::new(
        Page::Nucleus,
        "Idea chats",
        "nucleus.fork_profile",
        "Run on",
        Control::Select(|cx| agents("Same as the Nucleus", cx)),
    )
    .note("The chat you open on one idea")
    .words("fork agent profile")
    .scope(Scope::Workspace),
    Setting::new(Page::Nucleus, "Idea chats", "nucleus.fork_model", "Model", Control::Model("Nucli's choice"))
        .help("Nucli's choice is a cheaper one of the models it may use, haiku for Claude Code when it may use any, and the CLI's own choice for the others")
        .words("fork")
        .scope(Scope::Workspace),
    Setting::new(Page::Limits, "", "usage_limits", "Show usage limits", Control::Switch)
        .note("Asks each account for its numbers")
        .words("quota 5 hour week chip rate cost tokens spent"),
    Setting::new(
        Page::Limits,
        "",
        "limits.refresh_minutes",
        "Refresh every",
        Control::Number { min: 1.0, max: 1440.0, step: 1.0 },
    )
    .unit("min")
    .note("How often each account is asked")
    .help("Codex writes its numbers itself with each reply. After a refused request Nucli waits longer, up to an hour.")
    .words("delay interval usage update fetch poll often minutes"),
    Setting::new(
        Page::Limits,
        "",
        "limits.warn_percent",
        "Warn from",
        Control::Number { min: 30.0, max: 100.0, step: 5.0 },
    )
    .unit("%")
    .note("Red numbers, orange title bar icon")
    .words("percent threshold color high quota"),
    Setting::new(Page::Limits, "After a limit", "auto_ping", "Continue after the reset", Control::Switch)
        .note("Tells a stopped agent to go on")
        .help("Once the limit of a stopped agent resets, Nucli types a message into its tab.")
        .words("auto-ping autoping resume rate limit quota retry")
        .scope(Scope::Workspace),
    Setting::new(Page::Limits, "After a limit", "limits.message", "Message", Control::Text(settings::LIMIT_MESSAGE))
        .words("text prompt ping continue")
        .scope(Scope::Workspace),
    Setting::new(
        Page::Limits,
        "After a limit",
        "limits.grace_minutes",
        "Extra wait",
        Control::Number { min: 0.0, max: 720.0, step: 1.0 },
    )
    .unit("min")
    .note("After the reset, before it continues")
    .help("Until then the tab still counts as limited. More minutes keep several agents from starting at the very moment of the reset.")
    .words("grace delay minutes later"),
    Setting::new(Page::Terminal, "Text", "font", "Font", Control::Font)
        .words("family typeface letters text monospace")
        .scope(Scope::Workspace),
    Setting::new(
        Page::Terminal,
        "Text",
        "font_size",
        "Font size",
        Control::Number { min: 6.0, max: 48.0, step: 1.0 },
    )
    .words("zoom text bigger smaller larger terminal")
    .scope(Scope::Workspace),
    Setting::new(
        Page::Terminal,
        "Text",
        "line_height",
        "Line height",
        Control::Number { min: 1.0, max: 2.0, step: 0.05 },
    )
    .words("spacing gap rows text")
    .scope(Scope::Workspace),
    Setting::new(Page::Terminal, "Text", "ligatures", "Ligatures", Control::Switch).note("Joins -> and != into one sign").scope(Scope::Workspace),
    Setting::new(
        Page::Terminal,
        "Cursor",
        "cursor",
        "Cursor shape",
        Control::Choice(&[("Block", "block"), ("Bar", "bar"), ("Underline", "underline")]),
    )
    .words("cursor caret pointer")
    .scope(Scope::Workspace),
    Setting::new(Page::Terminal, "Cursor", "cursor_blink", "Cursor blinks", Control::Switch).words("cursor caret flash animation").scope(Scope::Workspace),
    Setting::new(
        Page::Terminal,
        "Screen",
        "terminal.padding",
        "Padding",
        Control::Choice(&[("Tight", "tight"), ("Normal", "normal"), ("Roomy", "roomy")]),
    )
    .words("margin space border edge")
    .scope(Scope::Workspace),
    Setting::new(
        Page::Terminal,
        "Screen",
        "terminal.minimum_contrast",
        "Minimum contrast",
        Control::Choice(&[("Off", "off"), ("3:1", "low"), ("4.5:1", "high"), ("7:1", "max")]),
    )
    .note("Lifts text that is hard to read")
    .help("Text too close to its background is drawn lighter or darker until it reaches this ratio.")
    .words("readable faint dim grey gray color accessibility")
    .scope(Scope::Workspace),
    Setting::new(Page::Terminal, "Screen", "terminal.prompt_at_bottom", "Prompt at the bottom", Control::Switch)
        .note("Even in an empty terminal")
        .words("anchor empty top line position")
        .only(!cfg!(windows))
        .scope(Scope::Workspace),
    Setting::new(Page::Terminal, "Mouse and clipboard", "terminal.copy_on_select", "Copy on select", Control::Switch)
        .words("selection clipboard mouse")
        .scope(Scope::Workspace),
    Setting::new(Page::Terminal, "Mouse and clipboard", "terminal.paste_warning", "Warn before pasting", Control::Switch)
        .note("Several lines that would run at once")
        .help("Asks first when the program has not turned on bracketed paste, so each line would run as soon as it arrives.")
        .words("paste multiline newline confirm safety clipboard bracketed")
        .scope(Scope::Workspace),
    Setting::new(Page::Terminal, "Mouse and clipboard", "terminal.clipboard_write", "Programs may copy", Control::Switch)
        .note("They write to your clipboard")
        .help("A program on another computer copies only while you use its tab.")
        .words("osc 52 clipboard remote ssh tmux vim yank")
        .scope(Scope::Workspace),
    Setting::new(
        Page::Terminal,
        "Mouse and clipboard",
        "terminal.right_click",
        "Right click",
        Control::Choice(&[("Menu", "menu"), ("Paste", "paste")]),
    )
    .help("With Paste, hold shift and right click for the menu.")
    .words("mouse context clipboard button"),
    Setting::new(
        Page::Terminal,
        "Mouse and clipboard",
        "terminal.scroll_speed",
        "Scroll speed",
        Control::Number { min: 0.25, max: 5.0, step: 0.25 },
    )
    .words("mouse wheel trackpad lines faster slower"),
    Setting::new(Page::Terminal, "Keyboard", "terminal.option_as_meta", "Option is Meta", Control::Switch)
        .note("Off types special characters")
        .words("alt key escape accents symbols international layout")
        .only(cfg!(target_os = "macos")),
    Setting::new(
        Page::Terminal,
        "History",
        "terminal.scrollback",
        "Scrollback",
        Control::Number { min: 0.0, max: 100000.0, step: 1000.0 },
    )
    .unit("lines")
    .zero("None")
    .note("For new tabs")
    .words("buffer history memory scroll back output")
    .scope(Scope::Workspace),
    Setting::new(
        Page::Terminal,
        "History",
        "terminal.restored_lines",
        "Kept on quit",
        Control::Number { min: 0.0, max: 100000.0, step: 1000.0 },
    )
    .unit("lines")
    .zero("Nothing")
    .note("Shown again at the next start")
    .help("Output of shell tabs and terminals saved on this computer. Agent tabs resume their own conversation.")
    .words("restore scrollback save disk privacy history"),
    Setting::new(Page::Terminal, "Environment", "env", "Variables", Control::Custom)
        .words("env environment variable export proxy editor path shell agent")
        .per_project(),
    Setting::new(Page::Terminal, "Shells", "shells", "Shells", Control::Custom)
        .words("zsh bash fish path detect powershell prompt command line arguments login environment"),
    Setting::new(Page::FileView, "Text", "editor.font", "Font", Control::Font)
        .note("Files only")
        .words("family typeface letters monospace editor"),
    Setting::new(Page::FileView, "Text", "editor.font_size", "Font size", Control::Select(sizes))
        .words("zoom text bigger smaller larger editor"),
    Setting::new(Page::FileView, "Text", "editor.wrap", "Wrap long lines", Control::Switch)
        .note("Instead of scrolling sideways")
        .words("wrap soft long line width"),
    Setting::new(Page::FileView, "Text", "editor.line_numbers", "Line numbers", Control::Switch)
        .words("gutter numbers"),
    Setting::new(Page::FileView, "Text", "editor.current_line", "Mark the current line", Control::Switch)
        .words("highlight cursor row active"),
    Setting::new(Page::FileView, "Text", "editor.highlight_same", "Mark the same word", Control::Switch)
        .note("Other places of the word at the cursor")
        .words("occurrences highlight selection matches"),
    Setting::new(Page::FileView, "Text", "editor.whitespace", "Show edge spaces", Control::Switch)
        .note("At the start and end of lines")
        .words("whitespace invisible tabs trailing dots render"),
    Setting::new(
        Page::FileView,
        "Text",
        "editor.ruler",
        "Ruler at column",
        Control::Number { min: 0.0, max: 200.0, step: 10.0 },
    )
    .zero("None")
    .note("A line at this width")
    .words("guide line width limit margin"),
    Setting::new(
        Page::FileView,
        "Indent",
        "editor.indent",
        "Tab key inserts",
        Control::Choice(&[("Spaces", "spaces"), ("A tab", "tab"), ("Like the file", "file")]),
    )
    .words("indentation detect"),
    Setting::new(
        Page::FileView,
        "Indent",
        "editor.tab_size",
        "Tab size",
        Control::Number { min: 1.0, max: 16.0, step: 1.0 },
    )
    .note("Width of a tab and of one indent")
    .words("indentation spaces width"),
    Setting::new(Page::FileView, "Saving", "editor.autosave", "Save when you leave", Control::Switch)
        .note("Another tab, pane or app")
        .help("A file saves when it loses focus. It does not save over a file that changed on disk meanwhile, and files of another computer still wait for you.")
        .words("autosave auto automatic focus"),
    Setting::new(Page::FileView, "Saving", "editor.trim_on_save", "Trim line ends", Control::Switch)
        .note("Removes spaces at line ends on save")
        .help("Takes away spaces and tabs at the end of every line of the file. In Markdown two spaces at a line end mean a line break.")
        .words("whitespace trailing strip clean"),
    Setting::new(Page::FileView, "Saving", "editor.final_newline", "End with a new line", Control::Switch)
        .note("Adds one on save when it is missing")
        .words("final newline eof last"),
    Setting::new(Page::FileView, "Changes", "diff.ignore_whitespace", "Ignore space changes", Control::Switch)
        .note("Lines that differ only in spaces")
        .help("A changed line that differs only in spaces or tabs shows as unchanged. The file and git stay as they are.")
        .words("diff whitespace indentation hide"),
    Setting::new(Page::FileView, "Path above a file", "breadcrumb_icons", "Icons", Control::Switch)
        .note("For folders, files and symbols")
        .words("breadcrumbs glyphs file header"),
    Setting::new(Page::FileView, "Path above a file", "breadcrumb_symbols", "Symbol at the cursor", Control::Switch)
        .note("The function or class you are in")
        .words("breadcrumbs"),
    Setting::new(Page::Files, "Files view", "files.hidden", "Hidden names", Control::List("None"))
        .note("Commas between. * matches any part")
        .help("Files and folders left out of the Files view, such as node_modules or *.log. A pattern with a / is matched from any folder, and ./ starts at the project.")
        .words("exclude ignore hide dotfiles folders")
        .scope(Scope::Workspace),
    Setting::new(Page::Files, "Files view", "files.show_ignored", "Show ignored files", Control::Switch)
        .note("Those git ignores, dimmed")
        .words("gitignore hide target build")
        .scope(Scope::Workspace),
    Setting::new(Page::Files, "Files view", "files.folders_first", "Folders first", Control::Switch)
        .words("sort order tree"),
    Setting::new(Page::Files, "Search", "search.exclude", "Never search in", Control::List("Nothing"))
        .note("Such as dist, vendor or *.min.js")
        .help("Left out of every search and every list of references, added to what the search's own exclude field says.")
        .words("exclude ignore find skip glob")
        .scope(Scope::Workspace),
    Setting::new(
        Page::Files,
        "Search",
        "search.max_file_mb",
        "Largest file",
        Control::Number { min: 1.0, max: 100.0, step: 1.0 },
    )
    .unit("MB")
    .note("Larger files are skipped")
    .words("find size limit big megabytes"),
    Setting::new(
        Page::Files,
        "Lists",
        "history.limit",
        "Conversations listed",
        Control::Number { min: 10.0, max: 2000.0, step: 50.0 },
    )
    .note("In the History view")
    .words("history sessions count limit"),
    Setting::new(
        Page::Files,
        "Lists",
        "commits.limit",
        "Commits listed",
        Control::Number { min: 50.0, max: 2000.0, step: 100.0 },
    )
    .note("In the History of commits view")
    .words("git log history count limit"),
    Setting::new(
        Page::Git,
        "Worktrees",
        "worktrees.isolate",
        "One for each agent",
        Control::Choice(&[("When needed", "needed"), ("Always", "every")]),
    )
    .note("For agents the Nucleus starts")
    .help("A worktree is a folder and branch of its own for one agent, inside the project. When needed: the Nucleus asks for one when agents work side by side. Always: each agent it starts in a git project gets one.")
    .words("isolate parallel folder nucleus agents")
    .per_project(),
    Setting::new(Page::Git, "Worktrees", "worktrees.branch_prefix", "Branch prefix", Control::Text("None"))
        .help("Put in front of the names of new branches. Branches that exist keep their names.")
        .words("name new branches")
        .per_project(),
    Setting::new(
        Page::Git,
        "Worktrees",
        "worktrees.land",
        "Land with",
        Control::Choice(&[("Rebase", "rebase"), ("Merge commit", "merge"), ("Squash", "squash")]),
    )
    .help("How the commits of a worktree reach the project's branch. Rebase puts them on top one by one, Merge commit joins the two lines, Squash makes one commit of them. A conflict changes nothing.")
    .words("nucli merge fast-forward one commit finish")
    .per_project(),
    Setting::new(Page::Git, "Worktrees", "worktrees.keep_branch", "Keep landed branches", Control::Switch)
        .note("The worktree goes, its branch stays")
        .words("delete remove after landing clean")
        .per_project(),
    Setting::new(Page::Git, "Every new worktree", "worktrees.copy", "Copy files", Control::List("None"))
        .note("Files git ignores, such as .env")
        .help("Files and folders that git ignores, such as .env, copied from the project. Commas between, * matches a part of a name and **/ any folder. Files that git tracks are there anyway. Links that lead out of the project are left out.")
        .words("env secrets certificates gitignore untracked config")
        .per_project(),
    Setting::new(Page::Git, "Every new worktree", "worktrees.setup", "Then run", Control::Text("Nothing"))
        .note("In the new folder, before the agent starts")
        .help("A command for your shell, such as npm ci. When it fails, the agent does not start and you see the output. Set here, it runs in every project without a command of its own, also in one you just cloned. NUCLI_PROJECT holds the project's folder.")
        .words("setup command install dependencies script hook prepare")
        .per_project(),
    Setting::new(
        Page::Chips,
        "Bar",
        "status_chips",
        "Show under",
        Control::Choice(&[("Focused pane", "focused"), ("Every pane", "every_pane"), ("Off", "off")]),
    )
    .words("split hide bar status none"),
    Setting::new(Page::Chips, "Chips", "hidden_chips", "Hidden chips", Control::Custom)
        .words("folder branch changes program skills model context session mcp"),
    Setting::new(Page::Chips, "Chips", "chip_order", "Order of the chips", Control::Custom),
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn leaves(value: &Value, path: String, found: &mut Vec<String>) {
        match value {
            Value::Object(inner) if !inner.is_empty() => {
                for (key, value) in inner {
                    leaves(value, if path.is_empty() { key.clone() } else { format!("{path}.{key}") }, found);
                }
            }
            _ => found.push(path),
        }
    }

    #[test]
    fn lists_every_setting_once() {
        let mut keys = Vec::new();
        leaves(&serde_json::to_value(settings::Settings::default()).unwrap(), String::new(), &mut keys);
        let mut listed: Vec<&str> = SETTINGS.iter().map(|setting| setting.key).collect();
        listed.sort();
        keys.sort();
        assert_eq!(listed, keys);
        assert!(SETTINGS.iter().all(|setting| setting.note.chars().count() <= 45));
        assert!(SETTINGS.iter().all(|setting| setting.name.chars().count() <= 27), "a longer name is cut");
        assert!(SETTINGS.iter().all(|setting| Page::all().any(|page| page == setting.page)));
    }

    #[test]
    fn controls_write_values_the_settings_accept() {
        for setting in SETTINGS {
            let values = match setting.control {
                Control::Switch => vec![json!(true), json!(false)],
                Control::Choice(choices) => choices.iter().map(|(_, value)| json!(value)).collect(),
                Control::Number { min, max, .. } => vec![json!(min.ceil() as u64), json!(max as u64)],
                Control::Select(_) if setting.key.ends_with("font_size") => Vec::new(),
                Control::Text(_) | Control::Model(_) | Control::Select(_) | Control::Font => vec![json!("text")],
                Control::List(_) => vec![json!(["text"])],
                Control::Custom => Vec::new(),
            };
            for value in values {
                let document = setting.path().iter().rev().fold(value.clone(), |inner, key| json!({ *key: inner }));
                let (settings, faults) = settings::parse(document.as_object().unwrap());
                assert!(faults.is_empty(), "{}: {faults:?}", setting.key);
                let stored = serde_json::to_value(settings).unwrap();
                let stored = stored.pointer(&format!("/{}", setting.key.replace('.', "/"))).unwrap();
                assert!(*stored == value || stored.as_f64() == value.as_f64() && stored.is_number(), "{}", setting.key);
            }
        }
    }

    #[test]
    fn knows_what_a_workspace_may_set() {
        assert_eq!(reach("restore_tabs", Layer::Workspace), Reach::Whole);
        assert_eq!(reach("nucleus", Layer::Workspace), Reach::Part);
        assert_eq!(reach("nucleus.features", Layer::Workspace), Reach::Part);
        assert_eq!(reach("nucleus.models", Layer::Workspace), Reach::Whole);
        assert_eq!(reach("auto", Layer::Workspace), Reach::None);
        assert_eq!(reach("uplink.share", Layer::Workspace), Reach::None);
        assert_eq!(reach("nucleus.profile", Layer::Workspace), Reach::None);
        assert_eq!(reach("chat", Layer::Workspace), Reach::Part);
        assert_eq!(reach("worktrees.setup", Layer::Project), Reach::Whole);
        assert_eq!(reach("tabs", Layer::Project), Reach::Part);
        assert_eq!(reach("tabs.position", Layer::Project), Reach::None);
        assert!(SETTINGS.iter().all(|setting| !setting.per_project || setting.scope == Scope::Workspace));
        assert!(find("font_size").unwrap().matches("font"));
        assert!(!find("auto_ping").unwrap().matches("font"));
        assert!(find("appearance").unwrap().matches("how do I make it dark"));
        assert!(find("font_size").unwrap().matches("bigger text"));
        assert!(find("uplink.port").unwrap().matches("uplink.po"));
        assert!(!find("uplink.port").unwrap().matches("ort"));
        assert!(find("ligatures").unwrap().matches("ligature"));
        assert_eq!(spot("Copy on select", "sel"), Some(8..11));
        assert_eq!(terms("the"), ["the"]);
    }
}
