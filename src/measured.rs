use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{Div, ParentElement, Pixels, Size, Styled, canvas};

thread_local! {
    static SIZES: RefCell<HashMap<&'static str, Size<Pixels>>> = RefCell::default();
}

pub fn mark(name: &'static str, element: Div) -> Div {
    let keep = move |size| SIZES.with_borrow_mut(|sizes| sizes.insert(name, size));
    element.child(canvas(move |bounds, _, _| keep(bounds.size), |_, _, _, _| {}).absolute().size_full())
}

pub fn size(name: &str) -> Option<Size<Pixels>> {
    SIZES.with_borrow(|sizes| sizes.get(name).copied())
}

pub fn clear() {
    SIZES.with_borrow_mut(HashMap::clear);
}
