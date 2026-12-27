use std::ops::Range;

use gpui::{
    App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Stateful,
    StatefulInteractiveElement, TextLayout, Window, div, point, px,
};

const REACH: f32 = if cfg!(any(target_os = "ios", target_os = "android")) { 10.0 } else { 0.0 };

fn struck(ranges: &[Range<usize>], reach: f32, index_at: impl Fn(Point<Pixels>) -> Option<usize>) -> Option<usize> {
    let around = [(0.0, 0.0), (0.0, -reach), (0.0, reach), (-reach, 0.0), (reach, 0.0)];
    around.into_iter().find_map(|(x, y)| {
        let index = index_at(point(px(x), px(y)))?;
        ranges.iter().position(|range| range.contains(&index))
    })
}

pub fn links(
    id: impl Into<ElementId>,
    text: impl IntoElement,
    layout: TextLayout,
    ranges: Vec<Range<usize>>,
    open: impl Fn(usize, Point<Pixels>, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div().id(id).child(text).on_click(move |event, window, cx| {
        let at = event.position();
        let link = |at: Point<Pixels>| struck(&ranges, REACH, |away| layout.index_for_position(at + away).ok());
        let pressed = match event {
            ClickEvent::Mouse(click) => click.down.position,
            _ => at,
        };
        if let Some(index) = link(at).filter(|index| link(pressed) == Some(*index)) {
            open(index, at, window, cx);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finger_beside_a_link_still_reaches_it() {
        let column = |x: f32| move |away: Point<Pixels>| Some((x + f32::from(away.x)).max(0.0) as usize / 8);
        let ranges = [2..5, 9..12];
        assert_eq!(struck(&ranges, 10.0, column(20.0)), Some(0));
        assert_eq!(struck(&ranges, 10.0, column(46.0)), Some(0));
        assert_eq!(struck(&ranges, 0.0, column(46.0)), None);
        assert_eq!(struck(&ranges, 10.0, column(66.0)), Some(1));
        assert_eq!(struck(&ranges, 10.0, column(130.0)), None);
    }
}
