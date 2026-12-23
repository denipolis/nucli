use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationElement, AnimationExt, App, ElementId, IntoElement, Pixels, SpringAnimation, SpringConfig,
    Styled, Window, black, ease_out_quint, px,
};

use crate::settings::Settings;

pub const FAST: Duration = Duration::from_millis(90);
pub const BASE: Duration = Duration::from_millis(140);
pub const SLOW: Duration = Duration::from_millis(200);

pub const NEAR: Pixels = px(4.0);
pub const FAR: Pixels = px(10.0);

const GLIDE: SpringConfig = SpringConfig::new(1700.0, 82.0, 1.0);

pub fn init(cx: &mut App) {
    follow(cx);
    cx.observe_global::<Settings>(follow).detach();
}

fn follow(cx: &mut App) {
    cx.set_reduce_motion(crate::settings::get(cx).reduce_motion);
}

pub trait Appear: Styled + IntoElement + Sized + 'static {
    fn appear(self, id: impl Into<ElementId>, duration: Duration, rise: Pixels) -> AnimationElement<Self> {
        let animation = Animation::new(duration).with_easing(ease_out_quint());
        self.with_animation(id, animation, move |this, delta| place(this, delta, rise))
    }

    fn dim(self, id: impl Into<ElementId>, alpha: f32) -> AnimationElement<Self> {
        let animation = Animation::new(BASE).with_easing(ease_out_quint());
        self.with_animation(id, animation, move |this, delta| this.bg(black().opacity(alpha * delta)))
    }
}

impl<E: Styled + IntoElement + 'static> Appear for E {}

pub fn glide(target: f32) -> SpringAnimation<f32> {
    SpringAnimation::new(GLIDE).to(target)
}

pub fn since<E: Styled>(element: E, born: Instant, rise: Pixels, window: &mut Window, cx: &App) -> E {
    if born.elapsed() >= SLOW || cx.reduce_motion() {
        return element;
    }
    window.request_animation_frame();
    place(element, eased(born, SLOW), rise)
}

pub fn born<E: Styled>(element: E, born: Option<Instant>, duration: Duration, rise: Pixels) -> E {
    match born.filter(|born| born.elapsed() < duration) {
        Some(born) => place(element, eased(born, duration), rise),
        None => element,
    }
}

pub fn eased(born: Instant, duration: Duration) -> f32 {
    ease_out_quint()((born.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.0))
}

fn place<E: Styled>(element: E, delta: f32, rise: Pixels) -> E {
    element.opacity(delta).relative().top(rise * (1.0 - delta))
}
