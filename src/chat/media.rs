use gpui::{
    App, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
};

use crate::terminal::links::Target;
use crate::uplink::files;

#[derive(IntoElement)]
pub struct Media {
    pub index: usize,
    pub path: String,
    pub caption: String,
    pub id: String,
    pub session: gpui::WeakEntity<crate::session::Session>,
    pub hover: Option<gpui::WeakEntity<crate::hover_card::HoverCard>>,
}

fn resolve(path: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    if roots.is_empty() || path.contains("://") || path.starts_with("\\") || path.starts_with("//") {
        return None;
    }
    let path = crate::paths::expand(path);
    let absolute = path.is_absolute();
    let roots: Vec<_> = roots.iter().filter_map(|root| root.canonicalize().ok()).collect();
    let paths = if absolute { vec![path] } else { roots.iter().map(|root| root.join(&path)).collect() };
    let temporary = [
        crate::kept::root(),
        std::env::temp_dir(),
        #[cfg(unix)]
        PathBuf::from("/tmp"),
    ];
    let temporary: Vec<_> = temporary.into_iter().filter_map(|root| root.canonicalize().ok()).collect();
    paths.into_iter().find_map(|path| {
        let path = path.canonicalize().ok()?;
        if !(roots.iter().any(|root| path.starts_with(root))
            || absolute && temporary.iter().any(|root| path.starts_with(root)))
        {
            return None;
        }
        let meta = path.metadata().ok()?;
        (meta.is_file() && meta.len() <= 512 * 1024 * 1024).then_some(path)
    })
}

pub(crate) fn relative_media(project: &str, path: &str) -> Option<String> {
    let (project, path) =
        (&crate::uplink::place::plain(Path::new(project)), &crate::uplink::place::plain(Path::new(path)));
    if project.is_empty() || path.contains("://") || path.starts_with("//") || path.starts_with('\\') {
        return None;
    }
    let path = path.replace('\\', "/");
    let project = project.replace('\\', "/");
    let relative = if path.starts_with('/') || path.as_bytes().get(1) == Some(&b':') {
        path.strip_prefix(project.trim_end_matches('/'))?.strip_prefix('/')?
    } else {
        path.trim_start_matches("./")
    };
    if relative.split('/').any(|part| matches!(part, "" | "." | "..") || part.contains([':', '\0'])) {
        return None;
    }
    Some(relative.into())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Origin {
    key: crate::uplink::wire::Key,
    tab: String,
    project: String,
    workspace: String,
}

impl Origin {
    fn current(session: &crate::session::Session, cx: &App) -> Option<Self> {
        let remote = session.remote.as_ref().filter(|remote| remote.online && !remote.root.is_empty())?;
        let uplink = crate::uplink::uplink(cx)?;
        let link = uplink.read(cx).links.get(&remote.key)?;
        let tab = link.catalog.as_ref()?.tab(&remote.tab)?;
        if tab.project != remote.root {
            return None;
        }
        Some(Self {
            key: remote.key,
            tab: remote.tab.clone(),
            project: remote.root.clone(),
            workspace: tab.workspace.clone(),
        })
    }

    pub(crate) fn from_link(key: crate::uplink::wire::Key, link: &crate::uplink::Link, tab: &str) -> Option<Self> {
        let tab = link.catalog.as_ref()?.tab(tab)?;
        if tab.project.is_empty() {
            return None;
        }
        Some(Self { key, tab: tab.id.clone(), project: tab.project.clone(), workspace: tab.workspace.clone() })
    }

    fn same_scope(&self, other: &Self) -> bool {
        self.key == other.key
            && self.tab == other.tab
            && self.project == other.project
            && self.workspace == other.workspace
    }
}

fn recorded(session: &crate::session::Session, index: usize) -> Option<&Origin> {
    let (agent, messages) = match &session.chat.agent {
        Some(agent) => (Some(agent.id.clone()), agent.messages()),
        None => (None, session.chat.messages.clone()),
    };
    let recorded = session.chat.remote_media_origins.get(&agent)?.get(index)?;
    recorded.origin.as_ref().filter(|_| messages.get(index).is_some_and(|message| recorded.matches(message)))
}

pub(crate) struct RecordedOrigin {
    origin: Option<Origin>,
    role: crate::messages::Role,
    length: usize,
    hash: u64,
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl RecordedOrigin {
    fn matches(&self, message: &crate::messages::Message) -> bool {
        self.role == message.role
            && message.text.get(..self.length).is_some_and(|prefix| text_hash(prefix) == self.hash)
    }
}

pub(crate) fn record_origins(
    origins: &mut Vec<RecordedOrigin>,
    messages: &[crate::messages::Message],
    origin: Option<Origin>,
) {
    origins.truncate(messages.len());
    for (index, message) in messages.iter().enumerate() {
        if let Some(recorded) = origins.get_mut(index).filter(|recorded| recorded.matches(message)) {
            recorded.length = message.text.len();
            recorded.hash = text_hash(&message.text);
            continue;
        }
        let recorded = RecordedOrigin {
            origin: origin.clone(),
            role: message.role,
            length: message.text.len(),
            hash: text_hash(&message.text),
        };
        if index < origins.len() {
            origins[index] = recorded;
        } else {
            origins.push(recorded);
        }
    }
}

pub(crate) fn there(session: &crate::session::Session, index: usize, path: &str, cx: &App) -> Result<PathBuf, String> {
    let scoped = recorded(session, index).and_then(|recorded| {
        let current = Origin::current(session, cx).filter(|current| recorded.same_scope(current))?;
        Some(Path::new(&current.project).join(relative_media(&current.project, path)?))
    });
    if let Some(path) = scoped {
        return Ok(path);
    }
    if let Some(Target::File(path, _)) = session.chat.links.get(path) {
        return Ok(path.clone());
    }
    match &session.remote {
        Some(remote) if files::outside(path) => {
            let path = remote.scoped(path);
            files::source(&remote.key, &path, cx).map(|_| PathBuf::from(path))
        }
        _ => Err("Media unavailable in the paired project.".into()),
    }
}

fn label(caption: &str, path: &str) -> SharedString {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    SharedString::from(if caption.is_empty() { name } else { caption }.to_string())
}

fn link(
    id: String,
    label: SharedString,
    path: PathBuf,
    session: gpui::WeakEntity<crate::session::Session>,
    theme: &crate::theme::Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(id))
        .cursor_pointer()
        .text_color(theme.accent)
        .underline()
        .text_decoration_color(theme.accent.opacity(0.6))
        .child(label)
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            let _ = session.update(cx, |_, cx| cx.emit(crate::session::SessionEvent::OpenPath(path.clone(), None)));
        })
}

impl Media {
    fn render_remote(self, cx: &App) -> gpui::Div {
        let theme = crate::ui::theme(cx);
        let found = self
            .session
            .read_with(cx, |session, cx| there(session, self.index, &self.path, cx))
            .unwrap_or_else(|_| Err(String::new()));
        match found {
            Ok(path) => div().flex().child(link(self.id, label(&self.caption, &self.path), path, self.session, &theme)),
            Err(reason) => div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(self.path)
                .child(self.caption)
                .child(div().text_color(theme.faint).child(reason)),
        }
    }
}

impl RenderOnce for Media {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.session.read_with(cx, |session, _| session.remote.is_some()).unwrap_or(false) {
            return self.render_remote(cx).into_any_element();
        }
        let roots = self
            .session
            .read_with(cx, |session, _| {
                if session.remote.is_some() {
                    return Vec::new();
                }
                let mut roots = vec![session.working_dir().to_path_buf(), session.project.clone()];
                roots.extend(session.chat.roots.clone());
                roots
            })
            .unwrap_or_default();
        let session_id = self.session.read_with(cx, |session, _| session.id.clone()).unwrap_or_default();
        let key = SharedString::from(format!("{session_id}-{}-{}-{roots:?}", self.id, self.path));
        let path = self.path.clone();
        let found = window.use_keyed_state(key.clone(), cx, move |_, cx| {
            cx.spawn(async move |this, cx| {
                let found = cx.background_executor().spawn(async move { resolve(&path, &roots) }).await;
                let _ = this.update(cx, |this: &mut Option<Option<PathBuf>>, cx| {
                    *this = Some(found);
                    cx.notify();
                });
            })
            .detach();
            None
        });
        let theme = crate::ui::theme(cx);
        let text = label(&self.caption, &self.path);
        let line = div().id(key).flex();
        let line = match found.read(cx).clone() {
            Some(Some(file)) => {
                let build = crate::chat_preview::on_file(&self.session, file.clone(), None, true);
                let spot = crate::hover_card::Spot { key: format!("media-{}-{}", self.index, self.id).into(), build };
                line.child(
                    link(self.id, text, file, self.session, &theme)
                        .relative()
                        .children(self.hover.map(|card| crate::hover_card::area(&card, spot))),
                )
            }
            Some(None) => {
                let missing = format!("{text}: file unavailable ({})", self.path);
                line.text_color(theme.faint).child(div().min_w_0().child(missing))
            }
            None => line.text_color(theme.muted).child(text),
        };
        line.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nucli_core::viz_media::picture;

    #[test]
    fn paired_media_paths_and_streamed_origins() {
        use crate::messages::{Message, Role};
        let origin = Origin {
            key: [1; 32],
            tab: "tab".into(),
            project: "/work/project".into(),
            workspace: "workspace-a".into(),
        };
        let moved = Origin { project: "/work/other".into(), ..origin.clone() };
        assert!(!origin.same_scope(&moved));
        assert!(!origin.same_scope(&Origin { key: [2; 32], ..origin.clone() }));
        assert!(!origin.same_scope(&Origin { tab: "other".into(), ..origin.clone() }));
        assert!(!origin.same_scope(&Origin { workspace: "other".into(), ..origin.clone() }));
        for path in ["reports/chart.png", "./reports/chart.png", "/work/project/reports/chart.png"] {
            assert_eq!(relative_media(&origin.project, path).as_deref(), Some("reports/chart.png"));
        }
        for path in [
            "../chart.png",
            "reports/../chart.png",
            "/work/project-other/chart.png",
            "https://example.com/chart.png",
            "//host/share/chart.png",
            "C:chart.png",
            "/tmp/chart.png",
        ] {
            assert!(relative_media(&origin.project, path).is_none(), "{path}");
        }
        assert_eq!(relative_media("C:\\work\\project", "C:\\work\\project\\clip.mp4").as_deref(), Some("clip.mp4"));
        let old = vec![Message::new(Role::Assistant, "```viz\nimage\nchart.png")];
        let mut origins = vec![];
        record_origins(&mut origins, &old, Some(origin.clone()));
        let mixed = vec![
            Message::new(Role::Assistant, "```viz\nimage\nchart.png\n```"),
            Message::new(Role::User, "next"),
            Message::new(Role::Assistant, "```viz\nvideo\nclip.mp4\n```"),
        ];
        record_origins(&mut origins, &mixed, Some(moved.clone()));
        assert_eq!(
            origins.iter().map(|record| record.origin.clone()).collect::<Vec<_>>(),
            vec![Some(origin.clone()), Some(moved.clone()), Some(moved.clone())]
        );
        record_origins(&mut origins, &mixed[..1], Some(moved));
        assert_eq!(origins.len(), 1);
        record_origins(&mut origins, &mixed, Some(origin.clone()));
        assert_eq!(origins[2].origin.as_ref(), Some(&origin));
    }

    #[test]
    fn local_assets_and_limits() {
        let root = std::env::temp_dir().join(format!("nucli-media-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("image with spaces.png");
        image::RgbImage::new(32, 24).save(&path).unwrap();
        assert_eq!(resolve("image with spaces.png", std::slice::from_ref(&root)), path.canonicalize().ok());
        assert!(picture(&path).is_some());
        assert!(resolve(path.to_str().unwrap(), &[]).is_none());
        assert!(resolve("https://example.com/image.png", std::slice::from_ref(&root)).is_none());
        assert!(resolve("missing.png", std::slice::from_ref(&root)).is_none());
        std::fs::write(&path, b"invalid").unwrap();
        assert!(picture(&path).is_none());
        image::RgbImage::new(4097, 1).save(&path).unwrap();
        assert!(picture(&path).is_none());
        assert!(resolve("/etc/hosts", std::slice::from_ref(&root)).is_none());
        #[cfg(unix)]
        {
            let link = root.join("outside.png");
            std::os::unix::fs::symlink("/etc/hosts", &link).unwrap();
            assert!(resolve("outside.png", std::slice::from_ref(&root)).is_none());
            std::fs::remove_file(link).unwrap();
        }
        assert!(resolve("../nucli-media-outside.png", std::slice::from_ref(&root)).is_none());
        std::fs::File::create(&path).unwrap().set_len(17 * 1024 * 1024).unwrap();
        assert!(picture(&path).is_none());
        std::fs::File::create(&path).unwrap().set_len(512 * 1024 * 1024 + 1).unwrap();
        assert!(resolve(path.to_str().unwrap(), std::slice::from_ref(&root)).is_none());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
