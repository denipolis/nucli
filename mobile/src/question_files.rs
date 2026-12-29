use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Image, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, div, img, px,
};
use nucli_core::kept::{Attached, FOLDER};
use nucli_core::theme::Theme;
use nucli_core::uplink::wire::Key;
use nucli_core::{icons, spinner};

use crate::home::Home;
use crate::link::Link;
use crate::transfers::LOST;
use crate::{native, ui};

const ROOM: (f32, f32) = (320.0, 200.0);

#[derive(Clone)]
pub enum Arrival {
    Loading,
    Picture(Arc<Image>, PathBuf),
    Failed(String),
}

impl Link {
    fn gather(&mut self, key: Key, file: Attached, cx: &mut Context<Self>) {
        let place = (key, file.id.clone());
        let wanted = match self.arrivals.get(&place) {
            None => true,
            Some(Arrival::Failed(reason)) => reason == LOST,
            Some(_) => false,
        };
        if !wanted || !file.valid() || !self.online.contains_key(&key) {
            return;
        }
        self.arrivals.insert(place.clone(), Arrival::Loading);
        let folder = std::env::temp_dir().join(format!("nucli-question-{}", std::process::id()));
        let target = folder.join(&file.id).join(&file.name);
        let saved = self.download_to(key, FOLDER, &file.place(), (target, file.size), cx);
        if let Some(transfer) = self.transfers.get_mut(&self.next_ask) {
            transfer.quiet = true;
        }
        let drawn = cx.background_executor().spawn(async move {
            let saved = saved.await.map_err(|_| LOST.to_string())??;
            let image = nucli_core::viz_media::small(&saved, 100 << 20, 8192, 256 << 20)
                .ok_or("This picture is too large to show here.")?;
            Ok::<_, String>(Arrival::Picture(image, saved))
        });
        cx.spawn(async move |this, cx| {
            let arrival = drawn.await.unwrap_or_else(Arrival::Failed);
            let _ = this.update(cx, |link, cx| {
                link.arrivals.insert(place, arrival);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Home {
    pub fn question_file(
        &self,
        key: Key,
        id: String,
        file: &Attached,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let frame = div().id(SharedString::from(id)).border_1().border_color(theme.border).bg(theme.background);
        if !file.is_picture() {
            let (glyph, path) = (icons::file(&file.name).0, file.place());
            return frame
                .flex()
                .items_center()
                .gap(px(10.0))
                .min_h(px(44.0))
                .px(px(12.0))
                .active(|style| style.bg(theme.hover))
                .child(div().flex_none().text_color(theme.accent).child(glyph))
                .child(div().flex_1().min_w_0().truncate().child(file.name.clone()))
                .child(div().flex_none().text_color(theme.faint).child(icons::CHEVRON_RIGHT))
                .on_click(cx.listener(move |home, _, window, cx| {
                    home.go_line(key, FOLDER.into(), path.clone(), None, window, cx)
                }))
                .into_any_element();
        }
        let arrival = self.link.read(cx).arrivals.get(&(key, file.id.clone())).cloned();
        if !matches!(arrival, Some(Arrival::Loading | Arrival::Picture(..))) {
            let (link, file) = (self.link.clone(), file.clone());
            cx.defer(move |cx| link.update(cx, |link, cx| link.gather(key, file, cx)));
        }
        let (width, height) = file.fit(ROOM.0, ROOM.1);
        let shown = div().w(px(width)).max_w_full().h(px(height));
        let middle = || div().size_full().flex().items_center().justify_center().text_size(ui::small());
        match arrival {
            Some(Arrival::Picture(image, saved)) => frame
                .child(
                    shown.relative().child(
                        img(nucli_core::thumbs::picture(image, width, height))
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    ),
                )
                .on_click(move |_, _, _| {
                    native::show(&saved);
                })
                .into_any_element(),
            Some(Arrival::Failed(reason)) => {
                let place = (key, file.id.clone());
                frame
                    .child(shown.min_w(px(200.0)).min_h(px(64.0)).child(middle().text_color(theme.faint).child(reason)))
                    .on_click(cx.listener(move |home, _, _, cx| {
                        home.link.update(cx, |link, cx| {
                            link.arrivals.remove(&place);
                            cx.notify();
                        })
                    }))
                    .into_any_element()
            }
            _ => frame
                .child(shown.child(middle().text_color(theme.accent).child(spinner::loading("Loading"))))
                .into_any_element(),
        }
    }
}
