use super::*;

impl MarkupView {
    fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = ui::theme(cx);
        let tools = Tool::ALL.into_iter().enumerate().map(|(index, tool)| {
            let on = tool == self.tool;
            div()
                .id(("markup-tool", index))
                .w(px(30.0))
                .py(px(4.0))
                .flex()
                .justify_center()
                .cursor_pointer()
                .when(on, |this| this.bg(theme.accent).text_color(theme.on_accent))
                .when(!on, |this| this.text_color(theme.muted).hover(|style| style.text_color(theme.accent)))
                .tooltip(ui::tooltip(format!("{} ({})", tool.title(), index + 1)))
                .child(glyph(tool))
                .on_click(cx.listener(move |view, _, _, cx| view.pick(tool, cx)))
        });
        let tools: Vec<_> = tools.collect();
        let colors = COLORS.into_iter().enumerate().map(|(index, color)| {
            let on = color == self.color;
            div()
                .id(("markup-color", index))
                .p(px(2.0))
                .border_1()
                .border_color(if on { theme.text } else { gpui::transparent_black() })
                .cursor_pointer()
                .tooltip(ui::tooltip(format!("{} ({})", COLOR_NAMES[index], Tool::ALL.len() + index + 1)))
                .child(div().size(px(12.0)).bg(rgb(color)))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.color = color;
                    cx.notify();
                }))
        });
        let colors: Vec<_> = colors.collect();
        let undo = self.history.can_undo();
        let key = if cfg!(target_os = "macos") { "⌘Z" } else { "Ctrl+Z" };
        div()
            .flex_none()
            .h_full()
            .w(px(44.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0))
            .border_r_1()
            .border_color(theme.border)
            .children(tools)
            .child(div().h(px(6.0)))
            .children(colors)
            .child(div().h(px(6.0)))
            .child(
                div()
                    .id("markup-undo")
                    .px(px(6.0))
                    .py(px(4.0))
                    .text_color(if undo { theme.muted } else { theme.faint })
                    .when(undo, |this| this.cursor_pointer().hover(|style| style.text_color(theme.accent)))
                    .tooltip(ui::tooltip(format!("Undo ({key})")))
                    .child(icons::UNDO)
                    .on_click(cx.listener(|view, _, _, cx| view.step_history(true, cx))),
            )
    }

    fn easel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = ui::theme(cx);
        let Some(natural) = self.natural() else {
            let reason = self.film.as_ref().and_then(|film| film.player.error.clone()).or(self.error.clone());
            return div().size_full().text_color(theme.faint).children(reason).into_any_element();
        };
        let page = self.shown_page();
        let frame = page.frame(natural);
        let shapes = shapes(&page, natural, self.moment(), self.editing.as_ref().map(|editing| editing.mark));
        let cropping = (self.tool == Tool::Crop).then(|| match (self.held, self.spots.first(), self.spots.last()) {
            (Some(Held::Draw), Some(from), Some(to)) => Some(area(*from, *to)),
            _ => self.history.page.crop,
        });
        let (shared, view, held) = (self.place.clone(), cx.entity(), self.held.is_some());
        let picture = self.picture.clone();
        let film = self.film.as_ref().and_then(|film| film.player.picture.clone());
        let accent = theme.accent;
        let paint = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, cx| {
                let place = Place::fit(bounds, frame, MOST_ZOOM);
                if shared.replace(place) != place {
                    let view = view.clone();
                    cx.defer(move |cx| view.update(cx, |_, cx| cx.notify()));
                }
                let shown = place.area(frame);
                let whole = place.area(Bounds::new(point(0.0, 0.0), size(natural.x, natural.y)));
                window.with_content_mask(Some(ContentMask { bounds: shown }), |window| {
                    if let Some(picture) = picture {
                        window.paint_quad(fill(shown, gpui::white()));
                        let _ = window.paint_image(shown, whole, Default::default(), picture, 0, false);
                    }
                    if let Some(film) = film {
                        film.paint(whole, window);
                    }
                    paint::shapes(&shapes, place, window, cx);
                    if let Some(crop) = cropping.flatten() {
                        let crop = place.area(crop);
                        for side in around(shown, crop) {
                            window.paint_quad(fill(side, black().opacity(0.6)));
                        }
                        window.paint_quad(gpui::outline(crop, accent, Default::default()));
                    }
                });
                if held {
                    follow(view, window);
                }
            },
        )
        .size_full();
        div()
            .id("markup-picture")
            .relative()
            .size_full()
            .cursor(match self.tool {
                Tool::Text => CursorStyle::IBeam,
                _ => CursorStyle::Crosshair,
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .child(paint)
            .children(self.label_box(natural, cx))
            .into_any_element()
    }

    fn label_box(&self, natural: Spot, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = ui::theme(cx);
        let editing = self.editing.as_ref()?;
        let mark = self.history.page.marks.get(editing.mark)?;
        let place = self.place.get();
        let page = self.shown_page();
        let labels = labels(&page, natural, self.moment());
        let label = labels.iter().find(|label| label.mark == editing.mark)?;
        let number = self.history.page.marks[..=editing.mark].iter().filter(|mark| mark.numbered()).count();
        let at = place.point(label.area.origin);
        let (view, index) = (cx.entity(), editing.mark);
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window_with_margin(px(8.0)).child(
                    div()
                        .w(px(LABEL_WIDTH))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .pr(px(6.0))
                        .bg(theme.elevated)
                        .border_1()
                        .border_color(rgb(mark.color))
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .when(mark.numbered(), |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .px(px(5.0))
                                    .bg(rgb(mark.color))
                                    .text_color(rgb(crate::markup::INK))
                                    .child(number.to_string()),
                            )
                        })
                        .when(!mark.numbered(), |this| this.pl(px(6.0)))
                        .child(div().flex_1().min_w_0().child(editing.input.clone()))
                        .child(
                            div()
                                .id("markup-remove")
                                .flex_none()
                                .text_color(theme.faint)
                                .hover(|style| style.text_color(theme.red))
                                .tooltip(ui::tooltip("Remove"))
                                .child(icons::CROSS)
                                .on_click(move |_, window, cx| {
                                    view.update(cx, |view, cx| {
                                        view.editing = None;
                                        view.remove(index);
                                        window.focus(&view.focus, cx);
                                        cx.notify();
                                    })
                                }),
                        ),
                ),
            )
            .into_any_element(),
        )
    }

    fn timeline(&self, details: Details, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = ui::theme(cx);
        let Some(film) = &self.film else { return div() };
        let (from, to) = self.cut();
        let time = film.player.time();
        let playing = film.player.playing() || film.resume;
        let flags: Vec<(f64, u32)> = self
            .history
            .page
            .moments()
            .into_iter()
            .map(|moment| {
                let mark = |mark: &&Mark| mark.at.is_some_and(|at| same_moment(at, moment));
                (moment, self.history.page.marks.iter().find(mark).map_or(COLORS[0], |mark| mark.color))
            })
            .collect();
        let (shared, cells) = (film.bar.clone(), film.cells.clone());
        let (accent, back, line) = (theme.accent, theme.surface, theme.text);
        let strip = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let mut bar = bounds;
                bar.origin.y += px(FLAG);
                bar.size.height -= px(FLAG);
                shared.set(bar);
                window.paint_quad(fill(bar, back));
                let wide = bar.size.width / CELLS as f32;
                for (index, cell) in cells.into_iter().enumerate() {
                    let Some(cell) = cell else { continue };
                    let place =
                        Bounds::new(bar.origin + point(wide * index as f32, px(0.0)), size(wide, bar.size.height));
                    let whole = gpui::ObjectFit::Cover.get_bounds(place, cell.size(0));
                    let _ = window.paint_image(place, whole, Default::default(), cell, 0, false);
                }
                let spot = |time: f64| at(bar, time, details.duration);
                let column = |left: Pixels, right: Pixels| {
                    Bounds::from_corners(point(left, bar.top()), point(right, bar.bottom()))
                };
                for side in [column(bar.left(), spot(from)), column(spot(to), bar.right())] {
                    window.paint_quad(fill(side, black().opacity(0.65)));
                }
                let cut = column(spot(from), spot(to));
                window.paint_quad(gpui::outline(cut, accent, Default::default()));
                window.paint_quad(fill(column(cut.left(), cut.left() + px(HANDLE)), accent));
                window.paint_quad(fill(column(cut.right() - px(HANDLE), cut.right()), accent));
                for (moment, color) in flags {
                    let middle = spot(moment);
                    let flag = Bounds::new(point(middle - px(FLAG / 2.0), bounds.top()), size(px(FLAG), px(FLAG)));
                    window.paint_quad(fill(flag, rgb(color)));
                    window.paint_quad(fill(column(middle - px(1.0), middle + px(1.0)), rgb(color)));
                }
                let now = Bounds::new(
                    point(spot(time) - px(1.0), bar.top() - px(3.0)),
                    size(px(2.0), bar.size.height + px(6.0)),
                );
                window.paint_quad(fill(now, line));
            },
        )
        .size_full();
        div()
            .flex_none()
            .w_full()
            .flex()
            .gap(px(10.0))
            .child(
                div()
                    .id("markup-play")
                    .flex_none()
                    .h(px(STRIP + FLAG))
                    .pt(px(FLAG))
                    .w(px(20.0))
                    .flex()
                    .items_center()
                    .text_color(theme.accent)
                    .cursor_pointer()
                    .tooltip(ui::tooltip(if playing { "Pause (space)" } else { "Play (space)" }))
                    .child(if playing { icons::PAUSE } else { icons::PLAY })
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_play(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("markup-strip")
                            .h(px(STRIP + FLAG))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                                    view.grab(event.position.x, window, cx)
                                }),
                            )
                            .child(strip),
                    )
                    .child(
                        div()
                            .pt(px(2.0))
                            .flex()
                            .justify_between()
                            .text_color(theme.muted)
                            .child(format!("{} to {}", clock(from), clock(to)))
                            .child(format!("{} / {}", clock(time), clock(details.duration))),
                    ),
            )
    }

    fn letter(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = ui::theme(cx);
        let target = self.target.as_ref().map(|target| address(target, cx));
        let ready = target.is_some() && self.natural().is_some() && !self.saving;
        let status = match (&self.error, self.saving) {
            (Some(reason), _) => Some((reason.clone().into(), theme.orange)),
            (None, true) => Some((format!("{} preparing", crate::spinner::MARK).into(), theme.muted)),
            (None, false) => None::<(gpui::SharedString, gpui::Hsla)>,
        };
        let focus = self.message.read(cx).focus_handle(cx);
        div()
            .flex_none()
            .w_full()
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(
                div()
                    .id("markup-message")
                    .px(px(8.0))
                    .py(px(6.0))
                    .cursor(CursorStyle::IBeam)
                    .on_click(move |_, window, cx| window.focus(&focus, cx))
                    .child(self.message.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(8.0))
                    .pb(px(6.0))
                    .text_color(theme.muted)
                    .child(match target {
                        Some((glyph, name)) => div()
                            .id("markup-target")
                            .min_w_0()
                            .flex()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(|style| style.text_color(theme.text))
                            .child(div().flex_none().text_color(glyph.1).child(glyph.0))
                            .child(div().min_w_0().truncate().child(format!("to {name}")))
                            .child(div().flex_none().child(icons::CHEVRON_DOWN))
                            .on_click(cx.listener(|_, event: &gpui::ClickEvent, _, cx| {
                                cx.emit(MarkupEvent::Choose(event.position()))
                            }))
                            .into_any_element(),
                        None => div().text_color(theme.faint).child("start an agent to send this").into_any_element(),
                    })
                    .child(div().flex_1())
                    .children(status.map(|(text, color)| {
                        div().min_w_0().truncate().text_color(color).child(crate::spinner::text(text))
                    }))
                    .child(
                        div()
                            .id("markup-add")
                            .flex_none()
                            .px(px(6.0))
                            .when(!ready, |this| this.text_color(theme.faint))
                            .when(ready, |this| {
                                this.cursor_pointer()
                                    .hover(|style| style.text_color(theme.accent))
                                    .on_click(cx.listener(|view, _, _, cx| view.finish(false, cx)))
                            })
                            .child("Add to chat"),
                    )
                    .child(
                        div()
                            .id("markup-send")
                            .flex_none()
                            .px(px(8.0))
                            .map(|this| match ready {
                                true => this
                                    .bg(theme.accent)
                                    .text_color(theme.on_accent)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|view, _, _, cx| view.finish(true, cx))),
                                false => this.bg(theme.hover).text_color(theme.faint),
                            })
                            .child(format!("{} Send", icons::SEND)),
                    ),
            )
    }
}

fn glyph(tool: Tool) -> &'static str {
    match tool {
        Tool::Box => icons::MARK_BOX,
        Tool::Arrow => icons::MARK_ARROW,
        Tool::Pen => icons::MARK_PEN,
        Tool::Text => icons::MARK_TEXT,
        Tool::Hide => icons::MARK_HIDE,
        Tool::Crop => icons::CROP,
    }
}

fn around(outer: Bounds<Pixels>, inner: Bounds<Pixels>) -> [Bounds<Pixels>; 4] {
    let side = |x: Range<Pixels>, y: Range<Pixels>| Bounds::from_corners(point(x.start, y.start), point(x.end, y.end));
    [
        side(outer.left()..outer.right(), outer.top()..inner.top()),
        side(outer.left()..outer.right(), inner.bottom()..outer.bottom()),
        side(outer.left()..inner.left(), inner.top()..inner.bottom()),
        side(inner.right()..outer.right(), inner.top()..inner.bottom()),
    ]
}

fn follow(view: Entity<MarkupView>, window: &mut Window) {
    let moved = view.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase.capture() {
            moved.update(cx, |view, cx| match event.pressed_button {
                Some(MouseButton::Left) => view.drag(event.position, cx),
                _ => view.release(event.position, window, cx),
            });
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase.capture() {
            view.update(cx, |view, cx| view.release(event.position, window, cx));
        }
    });
}

pub fn address(session: &Entity<Session>, cx: &App) -> ((&'static str, gpui::Hsla), String) {
    let (data, theme) = (session.read(cx), ui::theme(cx));
    if data.nucleus {
        return ((icons::NUCLEUS, theme.accent), "Nucleus".into());
    }
    let store = crate::store::store(cx).read(cx);
    let place = store
        .workspace_of(&data.id)
        .and_then(|workspace| workspace.project_of(&data.id))
        .filter(|project| !project.is_scratch())
        .map(|project| format!(" in {}", project.display_name()))
        .unwrap_or_default();
    let (glyph, color) = crate::chat::profile_glyph(data, cx);
    ((glyph, color.color(theme.dark)), format!("{}{place}", data.display_title()))
}

impl Render for MarkupView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ui::theme(cx);
        match &mut self.film {
            Some(film) if !film.polling && film.player.busy() => {
                film.polling = true;
                cx.on_next_frame(window, Self::poll);
            }
            None if self.picture.is_none() && self.error.is_none() => {
                let source = Resource::Path(Arc::from(self.draft.source.as_path()));
                match window.use_asset::<ImgResourceLoader>(&source, cx) {
                    Some(Ok(data)) if data.frame_count() > 0 => self.picture = Some(data),
                    Some(_) => self.error = Some("could not open the picture".into()),
                    None => {}
                }
            }
            _ => {}
        }
        let details = self.details();
        div()
            .id("markup")
            .key_context("Markup")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(|view, _: &crate::commands::Undo, _, cx| view.step_history(true, cx)))
            .on_action(cx.listener(|view, _: &crate::commands::Redo, _, cx| view.step_history(false, cx)))
            .size_full()
            .flex()
            .bg(theme.background)
            .child(self.rail(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(44.0))
                    .pt(px(16.0))
                    .pb(px(16.0))
                    .child(div().flex_1().min_h_0().w_full().child(self.easel(cx)))
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .max_w(px(900.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .children(details.map(|details| self.timeline(details, cx)))
                            .child(self.letter(cx)),
                    )
                    .child(
                        div()
                            .id("markup-close")
                            .absolute()
                            .top(px(8.0))
                            .right(px(12.0))
                            .px(px(4.0))
                            .cursor_pointer()
                            .text_color(theme.muted)
                            .hover(|style| style.text_color(theme.accent))
                            .tooltip(ui::tooltip("Close (escape)"))
                            .child(icons::CLOSE)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(MarkupEvent::Close))),
                    ),
            )
    }
}
