use std::sync::mpsc::Sender;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px,
};

use super::devices::{Access, Device, Lost, one_line};
use super::network::{Role, phone};
use super::protocol::Hello;
use super::wire::Key;
use super::{Uplink, invite, net};
use crate::icons;
use crate::motion::{self, Appear};
use crate::settings;
use crate::settings_view::{button, group};
use crate::store;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use crate::ui;
use crate::window::WorkspaceView;

pub struct Dialog {
    pub workspace: String,
    pub step: Step,
    pub error: Option<String>,
    code: Option<String>,
    opened: bool,
    input: Entity<TextInput>,
    focus: FocusHandle,
    _input: Subscription,
}

pub enum Step {
    Connect,
    Asked { key: Key, name: String, sas: String, joins: bool, answer: Sender<Option<Access>>, allowed: bool },
    Waiting { key: Option<Key>, name: String, sas: Option<String>, same: Option<Sender<bool>> },
    Permissions { key: Key, name: String },
    Role { key: Key, name: String, os: String, role: Role, chosen: bool },
    Joining { name: String },
    Joined { name: String, role: Role },
}

impl Step {
    fn number(&self) -> usize {
        match self {
            Step::Connect => 0,
            Step::Asked { .. } | Step::Waiting { .. } => 1,
            _ => 2,
        }
    }

    #[cfg(debug_assertions)]
    pub fn label(&self) -> &'static str {
        match self {
            Step::Connect => "connect",
            Step::Asked { .. } => "asked",
            Step::Waiting { .. } => "waiting",
            Step::Permissions { .. } => "permissions",
            Step::Role { .. } => "role",
            Step::Joining { .. } => "joining",
            Step::Joined { .. } => "joined",
        }
    }
}

const OLDER: &str = "A device with an older Nucli asked to connect. Update Nucli there, or use the code shown here.";
const STEPS: [&str; 3] = ["connect", "confirm", "role"];

fn window_of(workspace: &str, cx: &App) -> Option<gpui::WindowHandle<WorkspaceView>> {
    store::store(cx).read(cx).windows.get(workspace).copied()
}

fn with_uplink(cx: &mut App, change: impl FnOnce(&mut Uplink, &mut Context<Uplink>)) {
    if let Some(uplink) = super::uplink(cx) {
        uplink.update(cx, change);
    }
}

pub fn show(view: &WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>) {
    let workspace = view.workspace.clone();
    with_uplink(cx, |uplink, cx| uplink.open_dialog(&workspace, true, cx));
    if let Some(focus) = super::uplink(cx).and_then(|uplink| uplink.read(cx).dialog_focus(cx)) {
        window.focus(&focus, cx);
    }
}

impl Uplink {
    fn dialog_focus(&self, cx: &App) -> Option<FocusHandle> {
        let dialog = self.dialog.as_ref()?;
        Some(match dialog.step {
            Step::Connect => dialog.input.focus_handle(cx),
            _ => dialog.focus.clone(),
        })
    }

    fn refocus(&self, cx: &mut Context<Self>) {
        let Some(dialog) = &self.dialog else { return };
        let Some(handle) = window_of(&dialog.workspace, cx) else { return };
        let Some(focus) = self.dialog_focus(cx) else { return };
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| window.focus(&focus, cx));
        });
    }

    pub fn open_dialog(&mut self, workspace: &str, opened: bool, cx: &mut Context<Self>) {
        match self.dialog.as_mut() {
            Some(dialog) => {
                dialog.workspace = workspace.to_string();
                dialog.opened |= opened;
                if matches!(dialog.step, Step::Permissions { .. } | Step::Joined { .. }) {
                    dialog.step = Step::Connect;
                    dialog.error = None;
                }
            }
            None => {
                let input = cx.new(|cx| TextInput::new("name, address or link", cx));
                let subscription = cx.subscribe(&input, |uplink, input, event, cx| match event {
                    InputEvent::Submit => {
                        let text = input.read(cx).text.clone();
                        uplink.connect_to(&text, cx);
                    }
                    InputEvent::Cancel => uplink.close_dialog(cx),
                    _ => {}
                });
                self.dialog = Some(Dialog {
                    workspace: workspace.to_string(),
                    step: Step::Connect,
                    error: None,
                    code: None,
                    opened,
                    input,
                    focus: cx.focus_handle(),
                    _input: subscription,
                });
            }
        }
        if self.pairing().is_none() {
            self.start_pairing(cx);
        }
        cx.notify();
    }

    pub fn close_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(Step::Role { key, role, chosen, .. }) = self.dialog.as_ref().map(|dialog| &dialog.step) {
            let (key, role) = (*key, if *chosen { *role } else { Role::Watcher });
            self.invite(&key, role, cx);
        }
        let Some(mut dialog) = self.dialog.take() else { return };
        dialog.code = self.pairing().map(|(code, ..)| code);
        match &dialog.step {
            Step::Asked { answer, .. } => {
                let _ = answer.send(None);
            }
            Step::Waiting { .. } => self.shared.cancel_join(),
            _ => {}
        }
        self.cancel_pairing(cx);
        if let Some(handle) = window_of(&dialog.workspace, cx) {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |view, window, cx| view.focus_current(window, cx));
            });
        }
        self.dialog_left = Some(dialog);
        cx.notify();
    }

    fn finish_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(Step::Role { chosen, .. }) = self.dialog.as_mut().map(|dialog| &mut dialog.step) {
            *chosen = true;
        }
        self.close_dialog(cx);
    }

    fn set_step(&mut self, step: Step, cx: &mut Context<Self>) {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.step = step;
            dialog.error = None;
        }
        self.refocus(cx);
        cx.notify();
    }

    fn fail(&mut self, reason: String, cx: &mut Context<Self>) {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.step = Step::Connect;
            dialog.error = Some(reason);
        }
        self.refocus(cx);
        cx.notify();
    }

    fn nearby_addresses(&self, key: &Key) -> Vec<String> {
        self.nearby
            .iter()
            .filter(|nearby| nearby.key == *key)
            .flat_map(|nearby| nearby.addresses.iter().map(|address| address.to_string()))
            .collect()
    }

    pub fn connect_nearby(&mut self, key: Key, cx: &mut Context<Self>) {
        let Some(name) = self.nearby.iter().find(|nearby| nearby.key == key).map(|nearby| nearby.name.clone()) else {
            return;
        };
        self.connect_known(key, name, self.nearby_addresses(&key), cx);
    }

    fn connect_known(&mut self, key: Key, name: String, addresses: Vec<String>, cx: &mut Context<Self>) {
        self.set_step(Step::Waiting { key: Some(key), name, sas: None, same: None }, cx);
        net::join(addresses, None, Some(key), Access::View, settings::get(cx).uplink.port, &self.shared);
    }

    pub fn lost_computers(&self) -> Vec<(Key, String)> {
        let lost = self.roster.lost.iter().flat_map(Lost::computers);
        lost.map(|(key, device)| (key, device.name.clone())).collect()
    }

    pub fn add_again(&mut self, key: Key, cx: &mut Context<Self>) {
        let found = self.roster.lost.iter().flat_map(Lost::computers).find(|(lost, _)| *lost == key);
        let Some((_, device)) = found else { return };
        let (name, known) = (device.name.clone(), device.manual.iter().chain(&device.addresses).cloned());
        let addresses = self.nearby_addresses(&key).into_iter().chain(known).collect();
        self.connect_known(key, name, addresses, cx);
    }

    pub fn connect_to(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.trim();
        if let Some(invite) = invite::parse(text) {
            if invite.key.as_ref() == Some(self.identity()) {
                self.fail("That is the link of this computer. Open it on the other device.".into(), cx);
                return;
            }
            let found = invite.key.and_then(|key| self.nearby.iter().find(|nearby| nearby.key == key));
            let name = found.map_or_else(|| "the other device".to_string(), |nearby| nearby.name.clone());
            let mut addresses = invite.addresses;
            if let Some(key) = invite.key {
                addresses.extend(self.nearby_addresses(&key));
            }
            self.set_step(Step::Waiting { key: invite.key, name, sas: None, same: None }, cx);
            net::join(
                addresses,
                Some(invite.code),
                invite.key,
                Access::View,
                settings::get(cx).uplink.port,
                &self.shared,
            );
            return;
        }
        if text.is_empty() {
            self.fail("Type a name, an address or a link.".into(), cx);
            return;
        }
        let found = self
            .nearby
            .iter()
            .find(|nearby| nearby.name == text || nearby.addresses.iter().any(|address| address.to_string() == text));
        if let Some(key) = found.map(|nearby| nearby.key) {
            self.connect_nearby(key, cx);
            return;
        }
        self.set_step(Step::Waiting { key: None, name: text.to_string(), sas: None, same: None }, cx);
        net::join(vec![text.to_string()], None, None, Access::View, settings::get(cx).uplink.port, &self.shared);
    }

    pub fn allow(&mut self, cx: &mut Context<Self>) {
        if let Some(Step::Asked { answer, allowed, .. }) = self.dialog.as_mut().map(|dialog| &mut dialog.step)
            && !std::mem::replace(allowed, true)
        {
            let _ = answer.send(Some(Access::View));
            cx.notify();
        }
    }

    pub fn deny(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.as_ref() else { return };
        if let Step::Asked { answer, .. } = &dialog.step {
            let _ = answer.send(None);
        }
        if dialog.opened {
            self.set_step(Step::Connect, cx);
        } else {
            self.close_dialog(cx);
        }
    }

    pub(super) fn asked(
        &mut self,
        key: Key,
        hello: Hello,
        sas: String,
        invites: bool,
        answer: Sender<Option<Access>>,
        cx: &mut Context<Self>,
    ) {
        if self.device(&key).is_some_and(|device| device.blocked) {
            let _ = answer.send(None);
            return;
        }
        if let Some(Step::Waiting { key: waiting, .. }) = self.dialog.as_ref().map(|dialog| &dialog.step) {
            if *waiting != Some(key) || *self.identity() > key {
                let _ = answer.send(None);
                return;
            }
            self.shared.cancel_join();
        }
        let store = store::store(cx).read(cx);
        let workspace = self
            .dialog
            .as_ref()
            .map(|dialog| dialog.workspace.clone())
            .or_else(|| store.last_workspace.clone())
            .filter(|workspace| store.windows.contains_key(workspace))
            .or_else(|| store.windows.keys().next().cloned());
        let Some(workspace) = workspace else {
            let _ = answer.send(None);
            return;
        };
        self.open_dialog(&workspace, false, cx);
        let invites = self.roster.invites(&hello, invites);
        let joins = !hello.sign.is_empty() && invites == Ok(false);
        self.set_step(Step::Asked { key, name: one_line(&hello.name), sas, joins, answer, allowed: false }, cx);
        if let Some(handle) = window_of(&workspace, cx) {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            });
        }
    }

    pub(super) fn confirmed(
        &mut self,
        name: String,
        shown: String,
        answer: Option<Sender<bool>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(Step::Waiting { name: waiting, sas, same, .. }) =
            self.dialog.as_mut().map(|dialog| &mut dialog.step)
        {
            (*waiting, *sas, *same) = (one_line(&name), Some(shown), answer);
            cx.notify();
        }
    }

    pub fn confirm_same(&mut self, cx: &mut Context<Self>) {
        if let Some(Step::Waiting { same, .. }) = self.dialog.as_mut().map(|dialog| &mut dialog.step)
            && let Some(same) = same.take()
        {
            let _ = same.send(true);
            cx.notify();
        }
    }

    pub(super) fn older_asked(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.dialog.as_mut().filter(|dialog| matches!(dialog.step, Step::Connect)) {
            dialog.error = Some(OLDER.into());
            cx.notify();
        }
    }

    pub(super) fn join_failed(&mut self, reason: String, cx: &mut Context<Self>) {
        if matches!(self.dialog.as_ref().map(|dialog| &dialog.step), Some(Step::Waiting { .. })) {
            self.fail(reason, cx);
        }
    }

    pub(super) fn declined(&mut self, key: Key, name: String, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.as_ref() else { return };
        if !matches!(&dialog.step, Step::Asked { key: asked, .. } if *asked == key) {
            return;
        }
        if dialog.opened {
            self.fail(format!("{} stopped connecting.", one_line(&name)), cx);
        } else {
            self.close_dialog(cx);
        }
    }

    pub(super) fn pairing_failed(&mut self, attempts: u32, ended: bool, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.as_mut() else { return };
        dialog.error = Some(if ended {
            format!("Someone tried {attempts} wrong codes. This code no longer works; a new one is shown.")
        } else {
            let left = net::PAIRING_ATTEMPTS - attempts;
            format!("Someone tried to pair with a wrong code. {left} tries left for this code.")
        });
        cx.notify();
    }

    pub(super) fn dialog_paired(&mut self, key: Key, name: String, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            self.set_step(Step::Permissions { key, name }, cx);
        }
    }

    pub(super) fn dialog_role(&mut self, key: Key, name: String, os: &str, cx: &mut Context<Self>) {
        match self.dialog.is_some() {
            true => {
                let role = Role::choices(os)[0];
                self.set_step(Step::Role { key, name, os: os.into(), role, chosen: false }, cx)
            }
            false => self.invite(&key, Role::Watcher, cx),
        }
    }

    pub(super) fn dialog_joining(&mut self, name: String, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            self.set_step(Step::Joining { name }, cx);
        }
    }

    pub(super) fn dialog_joined(&mut self, cx: &mut Context<Self>) {
        if let Some(Step::Joining { name }) = self.dialog.as_ref().map(|dialog| &dialog.step) {
            let (name, role) = (name.clone(), self.role());
            self.set_step(Step::Joined { name, role }, cx);
        }
    }

    pub(super) fn dialog_refused(&mut self, reason: String, cx: &mut Context<Self>) {
        match self.dialog.is_some() {
            true => self.fail(reason, cx),
            false => self.note = Some(reason),
        }
    }

    pub fn choose(&mut self, chosen: Role, cx: &mut Context<Self>) {
        let own = match self.dialog.as_mut().map(|dialog| &mut dialog.step) {
            Some(Step::Role { role, chosen: made, .. }) => {
                (*role, *made) = (chosen, true);
                false
            }
            Some(Step::Joined { .. }) => true,
            _ => return,
        };
        if own {
            let me = self.me().to_string();
            let set = self.set_role(&me, chosen, cx);
            if let Some(dialog) = self.dialog.as_mut() {
                dialog.error = set.err();
                if let (None, Step::Joined { role, .. }) = (&dialog.error, &mut dialog.step) {
                    *role = chosen;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn keep_code(&mut self, cx: &mut Context<Self>) {
        if matches!(self.dialog.as_ref().map(|dialog| &dialog.step), Some(Step::Connect)) && self.pairing().is_none() {
            self.start_pairing(cx);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(dialog) = &self.dialog else { return };
        match (event.keystroke.key.as_str(), &dialog.step) {
            ("escape", Step::Asked { .. }) => self.deny(cx),

            ("escape", _) => self.close_dialog(cx),
            ("enter", Step::Permissions { .. } | Step::Role { .. } | Step::Joined { .. }) => self.finish_dialog(cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

pub fn primary(id: &'static str, label: impl Into<SharedString>, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(12.0))
        .bg(theme.accent)
        .text_color(theme.on_accent)
        .border_1()
        .border_color(theme.accent)
        .hover(|style| style.bg(theme.text).border_color(theme.text).text_color(theme.background))
        .child(label.into())
}

fn spinner(theme: &Theme) -> AnyElement {
    div().text_color(theme.accent).child(crate::spinner::spinner()).into_any_element()
}

fn heading(step: usize, title: String, description: String, theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .child(div().text_color(theme.faint).child(format!("{:02} / {:02}", step + 1, STEPS.len())))
        .child(div().text_size(px(22.0)).line_height(px(32.0)).child(title))
        .child(div().text_color(theme.muted).child(description))
}

fn section(title: &'static str, theme: &Theme) -> Div {
    div().pt(px(8.0)).text_color(theme.faint).child(title)
}

fn number(sas: Option<&str>, theme: &Theme) -> Div {
    let shown = match sas {
        Some(sas) => div().text_size(px(40.0)).line_height(px(52.0)).text_color(theme.accent).child(sas.to_string()),
        None => {
            div().h(px(52.0)).flex().items_center().child(crate::ui::loading("pairing-connecting", "Connecting", theme))
        }
    };
    group(theme).px(px(16.0)).py(px(12.0)).child(div().text_color(theme.faint).child("both screens show")).child(shown)
}

fn connect(dialog: &Dialog, uplink: &Uplink, cx: &App, theme: &Theme) -> Vec<AnyElement> {
    let mut body = vec![
        heading(
            0,
            "Add to your network".into(),
            "Add a phone or a computer once. From then on every computer of the network knows it and connects to it by itself.".into(),
            theme,
        )
        .into_any_element(),
    ];
    if let Some(code) = uplink.pairing().map(|(code, ..)| code).or_else(|| dialog.code.clone()) {
        let excluded = &settings::get(cx).uplink.excluded_networks;
        let addresses = uplink.port().map(|port| invite::local_addresses(port, excluded)).unwrap_or_default();
        let link = invite::link(&code, uplink.identity(), &addresses);
        body.push(
            group(theme)
                .flex_row()
                .gap(px(16.0))
                .p(px(12.0))
                .children(super::page::qr(&link, 4.0, theme))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .min_w_0()
                        .child("A phone")
                        .child(
                            div()
                                .text_color(theme.muted)
                                .child("Open Nucli Uplink, tap add computer and scan this code. The phone then reaches every computer of your network."),
                        )
                        .child(div().flex().child(button("pairing-copy", "copy link", theme).on_click(
                            move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(link.clone())),
                        )))
                        .child(div().text_color(theme.faint).child(
                            "The link works from anywhere this computer can be reached. Code and link change every 5 minutes.",
                        )),
                )
                .into_any_element(),
        );
    }
    let lost = uplink.lost_computers();
    if !lost.is_empty() {
        body.push(section("Were in your network", theme).into_any_element());
        let rows = lost.iter().cloned().enumerate().map(|(index, (key, name))| {
            div()
                .id(("pairing-lost", index))
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(6.0))
                .when(index > 0, |this| this.border_t_1().border_color(theme.border))
                .hover(|style| style.bg(theme.hover))
                .child(div().text_color(theme.orange).child(icons::DEVICE))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(button(SharedString::from(format!("pairing-again-{index}")), "add again", theme))
                .on_click(move |_, _, cx| with_uplink(cx, |uplink, cx| uplink.add_again(key, cx)))
        });
        body.push(group(theme).children(rows).into_any_element());
    }
    body.push(section("Computers nearby", theme).into_any_element());
    let mut nearby = group(theme);
    let found: Vec<_> = uplink
        .nearby
        .iter()
        .filter(|nearby| uplink.device(&nearby.key).is_none() && lost.iter().all(|(key, _)| *key != nearby.key))
        .collect();
    if found.is_empty() {
        nearby = nearby.child(
            div()
                .flex()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(6.0))
                .text_color(theme.muted)
                .child(spinner(theme))
                .child("Looking for computers on this network with Uplink on…"),
        );
    }
    for (index, device) in found.into_iter().enumerate() {
        let key = device.key;
        nearby = nearby.child(
            div()
                .id(("pairing-nearby", index))
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(6.0))
                .when(index > 0, |this| this.border_t_1().border_color(theme.border))
                .hover(|style| style.bg(theme.hover))
                .child(div().text_color(theme.accent).child(icons::DEVICE))
                .child(div().flex_none().child(if device.name.is_empty() {
                    "computer".to_string()
                } else {
                    device.name.clone()
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.faint)
                        .children(device.addresses.first().map(|address| address.to_string())),
                )
                .child(button(SharedString::from(format!("pairing-connect-{index}")), "connect", theme))
                .on_click(move |_, _, cx| with_uplink(cx, |uplink, cx| uplink.connect_nearby(key, cx))),
        );
    }
    body.push(nearby.into_any_element());
    body.push(section("Not listed", theme).into_any_element());
    let input = dialog.input.clone();
    body.push(
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(4.0))
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.border)
                    .child(input.clone()),
            )
            .child(button("pairing-connect-typed", "connect", theme).on_click(move |_, _, cx| {
                let text = input.read(cx).text.clone();
                with_uplink(cx, |uplink, cx| uplink.connect_to(&text, cx));
            }))
            .into_any_element(),
    );
    body.push(hidden(theme));
    body
}

fn hidden(theme: &Theme) -> AnyElement {
    let text = "Keep a workspace or folders of this computer out of it in Settings › Uplink, best before you add the first device.";
    div().text_color(theme.faint).child(text).into_any_element()
}

fn asked(name: &str, sas: &str, joins: bool, allowed: bool, theme: &Theme) -> Vec<AnyElement> {
    let after = format!("This computer then joins the network of {name}, and {name} chooses what it does there.");
    vec![
        heading(
            1,
            format!("{name} wants to connect"),
            format!("Allow it only if you are connecting {name} right now and it shows this number."),
            theme,
        )
        .into_any_element(),
        number(Some(sas), theme).into_any_element(),
        div()
            .text_color(theme.faint)
            .child("If the numbers are not the same, deny.")
            .when(joins, |this| this.child(div().pt(px(8.0)).text_color(theme.text).child(after)))
            .into_any_element(),
    ]
    .into_iter()
    .chain(allowed.then(|| still(format!("Now confirm the number on {name}"), theme)))
    .collect()
}

fn waiting(name: &str, sas: Option<&str>, asks: bool, theme: &Theme) -> Vec<AnyElement> {
    let about = match asks {
        true => format!("{name} asks whether to allow this computer. Does it show the same number?"),
        false => format!("{name} asks whether to allow this computer. Check that it shows the same number."),
    };
    vec![
        heading(1, format!("Waiting for {name}"), about, theme).into_any_element(),
        number(sas, theme).into_any_element(),
        still("waiting for an answer".into(), theme),
    ]
}

fn still(text: String, theme: &Theme) -> AnyElement {
    let line = div().flex().gap(px(8.0)).text_color(theme.muted);
    line.child(spinner(theme)).child(text).into_any_element()
}

fn choice(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    hint: &'static str,
    on: bool,
    theme: &Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .hover(|style| style.bg(theme.hover))
        .child(div().flex_none().text_color(if on { theme.accent } else { theme.muted }).child(icons::checkbox(on)))
        .child(div().flex_none().w(px(216.0)).when(!on, |this| this.text_color(theme.muted)).child(label))
        .child(div().flex_1().min_w_0().text_color(theme.faint).child(hint))
}

fn role_steps(name: &str, os: &str, role: Role, theme: &Theme) -> Vec<AnyElement> {
    let mut choices = group(theme);
    for (index, &option) in Role::choices(os).iter().enumerate() {
        choices = choices.child(
            choice(("network-role", index), option.label(), option.hint(), option == role, theme)
                .on_click(move |_, _, cx| with_uplink(cx, |uplink, cx| uplink.choose(option, cx))),
        );
    }
    let title = format!("What does {name} do in the network?");
    let about = match phone(os) {
        true => "A phone works on your computers. Nothing works on a phone.",
        false => "This counts for every computer of the network, not only for this one.",
    };
    let later = "Without a choice (esc) it only watches. Change it any time in Settings › Uplink, where you also throw out a lost device.";
    vec![
        heading(2, title, about.into(), theme).into_any_element(),
        choices.into_any_element(),
        div().text_color(theme.faint).child(later).into_any_element(),
    ]
}

fn joining(name: &str, theme: &Theme) -> Vec<AnyElement> {
    vec![
        heading(
            2,
            format!("Joining the network of {name}"),
            format!("Choose on {name} what this computer does in the network."),
            theme,
        )
        .into_any_element(),
        div()
            .flex()
            .gap(px(8.0))
            .text_color(theme.muted)
            .child(spinner(theme))
            .child(format!("waiting for {name}"))
            .into_any_element(),
    ]
}

fn joined(name: &str, role: Role, uplink: &Uplink, theme: &Theme) -> Vec<AnyElement> {
    let count = uplink.roster.network.as_ref().map_or(0, |network| network.members().count());
    let mut choices = group(theme);
    for (index, option) in uplink.role_choices(uplink.me(), std::env::consts::OS).into_iter().enumerate() {
        choices = choices.child(
            choice(("network-role", index), option.label(), option.hint(), option == role, theme)
                .on_click(move |_, _, cx| with_uplink(cx, |uplink, cx| uplink.choose(option, cx))),
        );
    }
    let about = format!(
        "{name} let this computer in. The network has {count} devices, and this computer connects to all of them by itself."
    );
    vec![
        heading(2, "This computer is in the network".into(), about, theme).into_any_element(),
        choices.into_any_element(),
    ]
}

fn permissions(key: Key, name: &str, device: Option<&Device>, theme: &Theme) -> Vec<AnyElement> {
    let access = device.map_or(Access::View, |device| device.access);
    vec![
        heading(
            2,
            format!("Paired with {name}"),
            format!("Choose what {name} can do with the tabs and projects this computer shares."),
            theme,
        )
        .into_any_element(),
        group(theme)
            .child(
                choice(
                    "pairing-view",
                    "view",
                    "watch tabs, read files, changes and history",
                    access == Access::View,
                    theme,
                )
                .on_click(move |_, _, cx| with_uplink(cx, |uplink, cx| uplink.set_access(&key, Access::View, cx))),
            )
            .child(
                choice(
                    "pairing-control",
                    "control",
                    "also type into tabs, start agents, change files and git, open any file",
                    access == Access::Control,
                    theme,
                )
                .on_click(move |_, _, cx| with_uplink(cx, |uplink, cx| uplink.set_access(&key, Access::Control, cx))),
            )
            .into_any_element(),
        div()
            .text_color(theme.faint)
            .child("Change it any time in Settings › Uplink. Which tabs are shared is set per project and tab.")
            .into_any_element(),
    ]
}

fn chips(current: usize, theme: &Theme) -> Div {
    div().flex().gap(px(4.0)).children(STEPS.iter().enumerate().map(|(position, title)| {
        let active = position == current;
        div()
            .flex()
            .gap(px(6.0))
            .px(px(6.0))
            .when(active, |this| this.bg(theme.accent).text_color(theme.on_accent))
            .when(position < current, |this| this.text_color(theme.muted))
            .when(position > current, |this| this.text_color(theme.faint))
            .child(if position < current { icons::CHECK.to_string() } else { format!("{}", position + 1) })
            .child(*title)
    }))
}

fn actions(step: &Step, theme: &Theme) -> Div {
    let close = |label: String| {
        button("pairing-close", label, theme).on_click(|_, _, cx| with_uplink(cx, |uplink, cx| uplink.close_dialog(cx)))
    };
    let row = div().flex().flex_none().items_center().gap(px(8.0));
    match step {
        Step::Connect => row.child(close(format!("{} close", icons::CLOSE))),
        Step::Waiting { same, .. } => {
            row.child(close(format!("{} cancel", icons::CLOSE))).children(same.as_ref().map(|_| {
                primary("pairing-same", format!("{} same number", icons::CHECK), theme)
                    .on_click(|_, _, cx| with_uplink(cx, |uplink, cx| uplink.confirm_same(cx)))
            }))
        }
        Step::Asked { allowed, .. } => row
            .child(
                button("pairing-deny", format!("{} deny", icons::CROSS), theme)
                    .on_click(|_, _, cx| with_uplink(cx, |uplink, cx| uplink.deny(cx))),
            )
            .children((!allowed).then(|| {
                primary("pairing-allow", format!("{} allow", icons::CHECK), theme)
                    .on_click(|_, _, cx| with_uplink(cx, |uplink, cx| uplink.allow(cx)))
            })),
        Step::Joining { .. } => row.child(close(format!("{} close", icons::CLOSE))),
        Step::Permissions { .. } | Step::Role { .. } | Step::Joined { .. } => row.child(
            primary("pairing-done", format!("{} done", icons::CHECK), theme)
                .on_click(|_, _, cx| with_uplink(cx, |uplink, cx| uplink.finish_dialog(cx))),
        ),
    }
}

pub fn is_open(workspace: &str, cx: &App) -> bool {
    let uplink = super::uplink(cx);
    uplink.is_some_and(|uplink| uplink.read(cx).dialog.as_ref().is_some_and(|dialog| dialog.workspace == workspace))
}

pub fn render(view: &mut WorkspaceView, window: &Window, cx: &App) -> Option<AnyElement> {
    let entity = super::uplink(cx)?;
    let uplink = entity.read(cx);
    let here = |dialog: &&Dialog| dialog.workspace == view.workspace;
    let dialog = uplink.dialog.as_ref().filter(here);
    let left = uplink.dialog_left.as_ref().filter(here);
    let pose = view.pairing_fade.follow(dialog.is_some(), window, cx)?;
    let dialog = dialog.or(left)?;
    let theme = ui::theme(cx);
    let mut body = match &dialog.step {
        Step::Connect => connect(dialog, uplink, cx, &theme),
        Step::Asked { name, sas, joins, allowed, .. } => asked(name, sas, *joins, *allowed, &theme),
        Step::Waiting { name, sas, same, .. } => waiting(name, sas.as_deref(), same.is_some(), &theme),
        Step::Permissions { key, name } => permissions(*key, name, uplink.device(key), &theme),
        Step::Role { name, os, role, .. } => role_steps(name, os, *role, &theme),
        Step::Joining { name } => joining(name, &theme),
        Step::Joined { name, role } => joined(name, *role, uplink, &theme),
    };
    if let Some(error) = &dialog.error {
        body.push(div().text_color(theme.red).child(error.clone()).into_any_element());
    }
    let step = dialog.step.number();
    let keys = entity.clone();
    let page = div()
        .id("pairing")
        .size_full()
        .occlude()
        .flex()
        .flex_col()
        .bg(theme.background)
        .when(pose.open, |this| {
            this.track_focus(&dialog.focus)
                .on_key_down(move |event, _, cx| keys.update(cx, |uplink, cx| uplink.key_down(event, cx)))
        })
        .when(cfg!(target_os = "macos"), |this| {
            this.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(38.0))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
        })
        .child(
            div().id("pairing-content").flex_1().min_h_0().overflow_y_scroll().flex().justify_center().child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .w_full()
                    .max_w(px(760.0))
                    .px(px(40.0))
                    .pt(px(if cfg!(target_os = "macos") { 56.0 } else { 32.0 }))
                    .pb(px(32.0))
                    .children(body)
                    .appear(("pairing-step", step), motion::SLOW, motion::NEAR),
            ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .px(px(16.0))
                .py(px(10.0))
                .border_t_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .child(chips(step, &theme))
                .child(actions(&dialog.step, &theme)),
        );
    let place = div().absolute().top_0().left_0().size_full();
    Some(place.child(pose.show(page, px(0.0))).into_any_element())
}
