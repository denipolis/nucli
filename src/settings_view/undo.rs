use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Task, Window, div, px,
};

use crate::motion::{self, Appear, Kept};
use crate::window::WorkspaceView;
use crate::{icons, ui};

type Undo = Rc<dyn Fn(&mut App)>;
pub type Place = fn(&mut WorkspaceView) -> Option<&mut Strip>;

struct Removed {
    text: SharedString,
    undo: Undo,
    _expires: Task<()>,
}

pub struct Strip {
    removed: Option<Removed>,
    kept: Kept<(SharedString, Undo)>,
}

impl Default for Strip {
    fn default() -> Strip {
        Strip { removed: None, kept: Kept::new(motion::BASE) }
    }
}

pub fn offer(
    view: &mut WorkspaceView,
    place: Place,
    text: impl Into<SharedString>,
    undo: impl Fn(&mut App) + 'static,
    cx: &mut Context<WorkspaceView>,
) {
    let expires = cx.spawn(async move |view, cx| {
        cx.background_executor().timer(Duration::from_secs(10)).await;
        let _ = view.update(cx, |view, cx| forget(view, place, cx));
    });
    if let Some(strip) = place(view) {
        strip.removed = Some(Removed { text: text.into(), undo: Rc::new(undo), _expires: expires });
    }
    cx.notify();
}

fn forget(view: &mut WorkspaceView, place: Place, cx: &mut Context<WorkspaceView>) {
    if let Some(strip) = place(view) {
        strip.removed = None;
    }
    cx.notify();
}

pub fn render(
    view: &mut WorkspaceView,
    place: Place,
    left: f32,
    window: &mut Window,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let strip = place(view)?;
    let removed = strip.removed.as_ref().map(|removed| (removed.text.clone(), removed.undo.clone()));
    let ((text, undo), pose) = strip.kept.follow(removed.as_ref(), |old, new| old.0 == new.0, window, cx)?;
    let theme = ui::theme(cx);
    let id = SharedString::from(format!("undo-{text}"));
    let text = div().min_w_0().truncate().child(text).appear(id, motion::BASE, px(0.0));
    let line = super::strip(theme.text, &theme).pl(px(left)).border_t_1().child(text).child(
        div()
            .id("undo")
            .flex_none()
            .px(px(8.0))
            .text_color(theme.accent)
            .hover(|style| style.bg(theme.hover))
            .child(format!("{} Undo", icons::DISCARD))
            .on_click(cx.listener(move |view, _, _, cx| {
                undo(cx);
                forget(view, place, cx);
            })),
    );
    let place = div().flex_none().when(!pose.open, |this| this.absolute().bottom_0().left_0().w_full());
    Some(place.child(pose.show(line, motion::NEAR)).into_any_element())
}
