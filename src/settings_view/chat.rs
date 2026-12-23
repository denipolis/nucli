use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui::{App, IntoElement, ParentElement, Styled, div, px, relative};

use super::row::Sheet;
use crate::messages::{Call, Message, Role};
use crate::settings::{self, ChatWidth};

fn messages() -> Vec<Message> {
    let diff = [
        " fn visible(&self) -> Vec<&Project> {",
        "-    self.projects.iter().collect()",
        "+    let query = self.query.to_lowercase();",
        "+    let found = |project: &&Project| project.name.contains(&query);",
        "+    self.projects.iter().filter(found).collect()",
        " }",
    ];
    let edit = Call {
        name: "Edit".into(),
        detail: "src/projects.rs".into(),
        count: 1,
        done: 1,
        result: Some("Added 3 lines, removed 1 line".into()),
        added: 3,
        removed: 1,
        diff: diff.map(String::from).to_vec(),
        ..Call::default()
    };
    let test = Call {
        name: "Bash".into(),
        detail: "cargo test projects".into(),
        count: 1,
        done: 1,
        result: Some("test result: ok. 14 passed".into()),
        output: Arc::from("test result: ok. 14 passed"),
        ..Call::default()
    };
    let now = SystemTime::now();
    let at = |minutes: u64| now.checked_sub(Duration::from_secs(minutes * 60));
    vec![
        Message { at: at(4), ..Message::new(Role::User, "Add a search box to the project list") },
        Message { call: Some(edit), ..Message::new(Role::Tool, "") },
        Message { call: Some(test), ..Message::new(Role::Tool, "") },
        Message {
            at: at(1),
            ..Message::new(Role::Assistant, "The list filters while you type. `esc` clears the search.")
        },
    ]
}

fn share(width: ChatWidth) -> f32 {
    match width {
        ChatWidth::Narrow => 0.6,
        ChatWidth::Normal => 0.75,
        ChatWidth::Wide => 0.9,
        ChatWidth::Full => 1.0,
    }
}

pub fn sample(sheet: &mut Sheet, cx: &App) {
    let own = sheet.scope().map_or_else(|| settings::get(cx), |id| settings::of(cx, id));
    let theme = crate::ui::theme_of(sheet.scope(), cx);
    let (size, line) = own.chat_text();
    let rows = crate::chat::sample(&messages(), own.chat, size, &theme);
    sheet.place(
        "sample",
        div()
            .my(px(8.0))
            .flex()
            .justify_center()
            .border_1()
            .border_color(sheet.theme.border)
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(px(size))
            .line_height(px(line))
            .overflow_hidden()
            .child(div().w(relative(share(own.chat.width))).flex().flex_col().pb(px(12.0)).children(rows))
            .into_any_element(),
    );
}
