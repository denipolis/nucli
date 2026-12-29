use std::{io::Read, path::Path, sync::Arc};

pub fn picture(path: &Path) -> Option<Arc<gpui::Image>> {
    small(path, 16 * 1024 * 1024, 4096, 96 * 1024 * 1024)
}

pub fn large_picture(path: &Path) -> Option<Arc<gpui::Image>> {
    small(path, 100 * 1024 * 1024, 16384, 1024 * 1024 * 1024)
}

pub fn small(path: &Path, bytes_limit: u64, side: u32, memory: u64) -> Option<Arc<gpui::Image>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(bytes_limit + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > bytes_limit {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(side);
    limits.max_image_height = Some(side);
    limits.max_alloc = Some(memory);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(960, 720);
    let mut encoded = std::io::Cursor::new(Vec::new());
    image.write_to(&mut encoded, image::ImageFormat::Png).ok()?;
    Some(Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, encoded.into_inner())))
}
