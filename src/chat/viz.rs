use crate::theme::Theme;
use gpui::{AnyElement, IntoElement};
use nucli_core::viz::Viz;

pub fn render(viz: Viz, theme: &Theme, id: String, index: usize, paint: &crate::chat_text::Paint) -> AnyElement {
    let (session, hover) = (paint.session.clone(), paint.hover.cloned());
    let media = |path, caption, id| super::media::Media { index, path, caption, id, session, hover }.into_any_element();
    match viz {
        Viz::Media { path, caption, .. } => media(path, caption, id),
        viz => nucli_core::viz_view::render(viz, theme, id, 1., |_, path, caption, id| media(path, caption, id)),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fenced_examples_keep_their_outer_boundary() {
        use super::super::{assistant_visual, closing_fence, fence, fence_body};
        assert_eq!(fence("````markdown"), Some(('`', 4, "markdown")));
        assert!(!closing_fence("```viz", '`', 4));
        assert!(!closing_fence("```", '`', 4));
        assert!(closing_fence("````", '`', 4));
        assert!(!closing_fence("```", '~', 3));
        assert!(closing_fence("~~~", '~', 3));
        assert!(!closing_fence("```viz", '`', 3));
        assert!(assistant_visual("```viz", "bar\n1 A", Some("```"), 0).is_some());
        assert!(assistant_visual("```viz", "bar\n1 A", None, 0).is_none());
        assert!(assistant_visual("    ```viz", "bar\n1 A", Some("```"), 0).is_none());
        assert!(assistant_visual("```viz", "bar\n1 A", Some("````"), 0).is_none());
        assert!(assistant_visual("```viz", "unknown", Some("```"), 0).is_none());
        let text = "Before\r\n```viz\r\nbar\r\n1 A\r\n```\r\nAfter";
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(fence_body(text, &lines, 2, 4), "bar\r\n1 A\r\n");
        assert!(assistant_visual(lines[1], fence_body(text, &lines, 2, 4), Some(lines[4]), 0).is_some());
    }
}
