use alacritty_terminal::index::Point;

const MIN_FONT_SIZE: f32 = 9.0;

pub(super) fn scale(font_size: f32, available: (usize, usize), grid: (usize, usize)) -> f32 {
    let fit = (available.0 as f32 / grid.0 as f32).min(available.1 as f32 / grid.1 as f32);
    fit.clamp((MIN_FONT_SIZE / font_size).min(1.0), 1.0)
}

#[derive(Default)]
pub(super) struct Viewport {
    pub left: usize,
    pub top: usize,
    visible: (usize, usize),
    limit: (usize, usize),
    panned: bool,
    horizontal_scroll: f32,
}

impl Viewport {
    pub fn update(&mut self, grid: (usize, usize), visible: (usize, usize), cursor: Point, history: usize) {
        let limit = (grid.0.saturating_sub(visible.0), grid.1.saturating_sub(visible.1));
        let resized = self.visible != visible || self.limit != limit;
        self.visible = visible;
        self.limit = limit;
        self.left = self.left.min(limit.0);
        self.top = self.top.min(limit.1);
        if resized {
            self.panned = false;
        }
        if history == 0 && !self.panned {
            self.keep_visible(cursor.column.0, cursor.line.0.max(0) as usize);
        }
    }

    fn keep_visible(&mut self, column: usize, row: usize) {
        self.left = self.left.clamp(column.saturating_sub(self.visible.0.saturating_sub(1)), column).min(self.limit.0);
        self.top = self.top.clamp(row.saturating_sub(self.visible.1.saturating_sub(1)), row).min(self.limit.1);
    }

    pub fn reveal(&mut self, column: usize, row: usize) {
        self.panned = true;
        self.keep_visible(column, row);
    }

    pub fn follow_cursor(&mut self) {
        if self.panned {
            self.left = 0;
            self.top = 0;
        }
        self.panned = false;
    }

    pub fn horizontal_overflow(&self) -> bool {
        self.limit.0 > 0
    }

    pub fn overflows(&self) -> bool {
        self.limit != (0, 0)
    }

    pub fn vertical_overflow(&self) -> bool {
        self.limit.1 > 0
    }

    pub fn scroll_horizontal(&mut self, columns: f32) -> bool {
        self.horizontal_scroll += columns;
        let whole = self.horizontal_scroll.trunc() as i32;
        self.horizontal_scroll -= whole as f32;
        let previous = self.left;
        self.left = self.left.saturating_add_signed((whole as isize).saturating_neg()).min(self.limit.0);
        let changed = self.left != previous;
        self.panned |= changed;
        changed
    }

    pub fn scroll_vertical(&mut self, lines: i32, history: usize) -> i32 {
        self.panned = true;
        if lines > 0 {
            let moved = self.top.min(lines as usize);
            self.top -= moved;
            lines - moved as i32
        } else {
            let down = lines.unsigned_abs() as usize;
            let history = history.min(down);
            self.top = (self.top + down - history).min(self.limit.1);
            -(history as i32)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::index::{Column, Line};

    #[test]
    fn scales_to_fit_with_a_readable_minimum() {
        assert_eq!(scale(12.0, (100, 50), (80, 40)), 1.0);
        assert_eq!(scale(12.0, (60, 35), (80, 40)), 0.75);
        assert_eq!(scale(12.0, (15, 20), (80, 40)), 0.75);
        assert_eq!(scale(6.0, (15, 20), (80, 40)), 1.0);
    }

    #[test]
    fn pans_to_the_cursor_and_allows_scrolling_away() {
        let mut viewport = Viewport::default();
        let cursor = Point::new(Line(39), Column(70));
        viewport.update((84, 40), (20, 10), cursor, 0);
        assert_eq!((viewport.left, viewport.top), (51, 30));
        assert!(viewport.scroll_horizontal(50.0));
        assert_eq!(viewport.scroll_vertical(15, 0), 0);
        viewport.update((84, 40), (20, 10), cursor, 0);
        assert_eq!((viewport.left, viewport.top), (1, 15));
        assert!(viewport.scroll_horizontal(-100.0));
        assert_eq!(viewport.left, 64);
        viewport.follow_cursor();
        viewport.update((84, 40), (20, 10), cursor, 0);
        assert_eq!((viewport.left, viewport.top), (51, 30));
        viewport.update((84, 40), (84, 40), cursor, 0);
        assert_eq!((viewport.left, viewport.top), (0, 0));
    }

    #[test]
    fn scrolls_through_the_live_grid_and_scrollback() {
        let mut viewport = Viewport::default();
        viewport.update((84, 40), (84, 10), Point::new(Line(39), Column(0)), 0);
        assert_eq!(viewport.scroll_vertical(35, 0), 5);
        assert_eq!(viewport.top, 0);
        assert_eq!(viewport.scroll_vertical(-3, 5), -3);
        assert_eq!(viewport.top, 0);
        assert_eq!(viewport.scroll_vertical(-5, 2), -2);
        assert_eq!(viewport.top, 3);
        assert_eq!(viewport.scroll_vertical(-50, 0), 0);
        assert_eq!(viewport.top, 30);
    }
}
