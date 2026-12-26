use std::borrow::Cow;
use std::sync::{Arc, LazyLock};

use gpui::{AssetSource, SharedString, SvgRenderer};

pub const FAMILY: &str = "Maple Mono NF";

pub fn bundled() -> Vec<Cow<'static, [u8]>> {
    vec![
        Cow::Borrowed(include_bytes!("../../assets/fonts/MapleMono-NF-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/MapleMono-NF-Bold.ttf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/MapleMono-NF-Italic.ttf")),
        Cow::Borrowed(include_bytes!("../../assets/fonts/MapleMono-NF-BoldItalic.ttf")),
    ]
}

struct Bundled;

impl AssetSource for Bundled {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(path.contains("IBMPlex").then(|| bundled().swap_remove(0)))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

pub fn svg_renderer() -> &'static SvgRenderer {
    static RENDERER: LazyLock<SvgRenderer> = LazyLock::new(|| SvgRenderer::new(Arc::new(Bundled)));
    &RENDERER
}
