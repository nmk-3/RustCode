//! Bounded local raster preview, separate from editable documents.
//! A single worker decodes only visible images; hidden tabs own no texture.
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions, Vec2, Rect, RichText, vec2};
use image::{ImageDecoder, ImageFormat, ImageReader, Limits, metadata::Orientation};
use std::{
    collections::HashMap, fs, io::{Cursor, Read}, path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc}, time::SystemTime,
};

use crate::{i18n::t, theme::Theme};

const MAX_ENCODED: u64 = 32 * 1024 * 1024;
const MAX_PIXELS_BYTES: u64 = 32 * 1024 * 1024;
const MAX_SIDE: u32 = 4096;

fn format(path: &Path) -> Option<ImageFormat> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" | "jpe" | "jfif" => Some(ImageFormat::Jpeg),
        "bmp" => Some(ImageFormat::Bmp),
        _ => None,
    }
}

pub(crate) fn supported(path: &Path) -> bool { format(path).is_some() }

#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    bytes: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
    #[cfg(windows)]
    identity: Option<crate::document::ReadIdentity>,
}
impl Stamp {
    fn from_metadata(metadata: fs::Metadata) -> Option<Self> {
        if !metadata.is_file() { return None; }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            bytes: metadata.len(), modified: metadata.modified().ok(),
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino(), metadata.ctime(), metadata.ctime_nsec()),
            #[cfg(windows)]
            identity: None,
        })
    }
    fn from_file(file: &fs::File) -> std::io::Result<Option<Self>> {
        let stamp = Self::from_metadata(file.metadata()?);
        // Windows length/mtime alone cannot distinguish a normal replacement
        // preserving its timestamps. Reuse the editor's read-only native ID
        // and change-time probe from the same open file handle.
        #[cfg(windows)]
        let stamp = stamp.map(|mut stamp| {
            stamp.identity = crate::document::read_file_identity(file);
            stamp
        });
        Ok(stamp)
    }
    fn path(path: &Path) -> Option<Self> {
        #[cfg(windows)]
        return Self::from_file(&crate::document::open_regular(path).ok()?).ok().flatten();
        #[cfg(not(windows))]
        fs::metadata(path).ok().and_then(Self::from_metadata)
    }
}

#[derive(Debug)]
enum Failure {
    TooLarge,
    Dimensions,
    Invalid,
    Changed,
    Io(std::io::Error),
    Cancelled,
}

impl Failure {
    fn detail(&self) -> String {
        match self {
            Self::TooLarge => crate::tr!("Files larger than {mb} MB cannot be read", mb = 32),
            // Keep format-specific limits visible without promising support for
            // arbitrary dimensions. Errors from codecs/OS are technical details.
            Self::Dimensions => "Image preview limit: 4096 px / 32 MiB RGBA (GPU capability may be lower)".into(),
            Self::Invalid => "Invalid or unsupported raster image (PNG / JPEG / BMP)".into(),
            Self::Changed => t("File changed during preview.").into_owned(),
            Self::Io(error) => error.to_string(),
            Self::Cancelled => t("Loading…").into_owned(),
        }
    }
}

struct Decoded {
    image: ColorImage,
    bytes: u64,
}

fn decode(path: &Path, gpu_side: u32, cancel: &AtomicBool) -> (Option<Stamp>, Result<Decoded, Failure>) {
    let mut stamp = None;
    let result = (|| {
        if cancel.load(Ordering::Relaxed) { return Err(Failure::Cancelled); }
        let format = format(path).ok_or(Failure::Invalid)?;
        let mut file = crate::document::open_regular(path).map_err(Failure::Io)?;
        let before = Stamp::from_file(&file).map_err(Failure::Io)?.ok_or(Failure::Invalid)?;
        stamp = Some(before.clone());
        if before.bytes > MAX_ENCODED { return Err(Failure::TooLarge); }
        // Never trust just metadata: a growing file still cannot exceed the budget.
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 32 * 1024];
        loop {
            if cancel.load(Ordering::Relaxed) { return Err(Failure::Cancelled); }
            let n = file.read(&mut buffer).map_err(Failure::Io)?;
            if n == 0 { break; }
            if bytes.len() as u64 + n as u64 > MAX_ENCODED { return Err(Failure::TooLarge); }
            bytes.extend_from_slice(&buffer[..n]);
        }
        if before.bytes != bytes.len() as u64
            || Stamp::from_file(&file).map_err(Failure::Io)?.as_ref() != Some(&before)
            || Stamp::path(path).as_ref() != Some(&before) {
            return Err(Failure::Changed);
        }
        if cancel.load(Ordering::Relaxed) { return Err(Failure::Cancelled); }
        if image::guess_format(&bytes).ok() != Some(format) { return Err(Failure::Invalid); }
        let side = MAX_SIDE.min(gpu_side);
        let mut limits = Limits::default();
        limits.max_image_width = Some(side);
        limits.max_image_height = Some(side);
        limits.max_alloc = Some(MAX_PIXELS_BYTES);
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        reader.limits(limits.clone());
        let map_error = |error: image::ImageError| match error {
            image::ImageError::Limits(_) => Failure::Dimensions,
            _ => Failure::Invalid,
        };
        let mut decoder = reader.into_decoder().map_err(map_error)?;
        let (w, h) = decoder.dimensions();
        if w == 0 || h == 0 || w > side || h > side
            || u64::from(w) * u64::from(h) * 4 > MAX_PIXELS_BYTES
            || decoder.total_bytes() > MAX_PIXELS_BYTES {
            return Err(Failure::Dimensions);
        }
        limits.reserve(decoder.total_bytes()).map_err(map_error)?;
        decoder.set_limits(limits).map_err(map_error)?;
        if cancel.load(Ordering::Relaxed) { return Err(Failure::Cancelled); }
        let orientation = if format == ImageFormat::Jpeg {
            decoder.orientation().map_err(map_error)?
        } else {
            Orientation::NoTransforms
        };
        if cancel.load(Ordering::Relaxed) { return Err(Failure::Cancelled); }
        let rgba = image::DynamicImage::from_decoder(decoder).map_err(map_error)?.into_rgba8();
        if cancel.load(Ordering::Relaxed) { return Err(Failure::Cancelled); }
        let image = oriented_color_image(&rgba, orientation, cancel)?;
        if cancel.load(Ordering::Relaxed) { return Err(Failure::Cancelled); }
        if Stamp::path(path).as_ref() != Some(&before) { return Err(Failure::Changed); }
        Ok(Decoded { image, bytes: before.bytes })
    })();
    (stamp, result)
}

// Convert directly to the final egui buffer: rotations/reflections must not
// allocate a second full RGBA image in addition to the normal preview buffer.
fn oriented_color_image(rgba: &image::RgbaImage, orientation: Orientation, cancel: &AtomicBool) -> Result<ColorImage, Failure> {
    use Orientation::*;
    let (w, h) = rgba.dimensions();
    if orientation == NoTransforms {
        return Ok(ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw()));
    }
    let (out_w, out_h) = match orientation {
        Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH => (h, w),
        _ => (w, h),
    };
    // Both axes use the same checked GPU/side bound and the pixel count is
    // unchanged by orientation, so the original allocation budget still holds.
    let mut pixels = Vec::with_capacity(out_w as usize * out_h as usize);
    for y in 0..out_h {
        if cancel.load(Ordering::Relaxed) { return Err(Failure::Cancelled); }
        for x in 0..out_w {
            let (sx, sy) = match orientation {
                NoTransforms => (x, y),
                FlipHorizontal => (w - 1 - x, y),
                Rotate180 => (w - 1 - x, h - 1 - y),
                FlipVertical => (x, h - 1 - y),
                Rotate90FlipH => (y, x),
                Rotate90 => (y, h - 1 - x),
                Rotate270FlipH => (w - 1 - y, h - 1 - x),
                Rotate270 => (w - 1 - y, x),
            };
            let [r, g, b, a] = rgba.get_pixel(sx, sy).0;
            pixels.push(egui::Color32::from_rgba_unmultiplied(r, g, b, a));
        }
    }
    Ok(ColorImage::new([out_w as usize, out_h as usize], pixels))
}

struct Picture {
    texture: TextureHandle,
    bytes: u64,
}
struct Entry {
    generation: u64,
    stamp: Option<Stamp>,
    ready: Option<Result<Picture, Failure>>,
}
type DecodeResult = (Option<Stamp>, Result<Decoded, Failure>);
struct Pending {
    path: PathBuf,
    generation: u64,
    cancel: Arc<AtomicBool>,
    receiver: mpsc::Receiver<DecodeResult>,
}

#[derive(Default)]
pub(crate) struct ImagePreviews {
    entries: HashMap<PathBuf, Entry>,
    next: u64,
    pending: Option<Pending>,
}

impl Drop for ImagePreviews {
    fn drop(&mut self) {
        if let Some(pending) = &self.pending { pending.cancel.store(true, Ordering::Relaxed); }
    }
}

impl ImagePreviews {
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&Path) -> bool) {
        self.entries.retain(|path, _| keep(path));
        self.cancel_obsolete();
    }

    fn cancel_obsolete(&mut self) {
        if let Some(pending) = &self.pending
            && self.entries.get(&pending.path).is_none_or(|e| e.generation != pending.generation) {
            pending.cancel.store(true, Ordering::Relaxed);
            // If decode already completed, drop its unconsumed pixels immediately.
            if !matches!(pending.receiver.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                self.pending = None;
            }
        }
    }

    pub(crate) fn invalidate_all(&mut self) {
        self.entries.clear();
        self.cancel_obsolete();
    }

    pub(crate) fn invalidate_changed(&mut self) -> bool {
        let previous = self.entries.len();
        self.entries.retain(|path, entry| entry.ready.is_some() && Stamp::path(path) == entry.stamp);
        self.cancel_obsolete();
        previous != self.entries.len()
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending else { return };
        let outcome = match pending.receiver.try_recv() {
            Ok(value) => value,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => (None, Err(Failure::Invalid)),
        };
        let pending = self.pending.take().expect("polled worker");
        if let Some(entry) = self.entries.get_mut(&pending.path)
            && entry.generation == pending.generation {
            entry.stamp = outcome.0;
            let gpu_side = ctx.input(|i| i.max_texture_side);
            entry.ready = Some(outcome.1.and_then(|decoded| {
                if decoded.image.resolution().iter().any(|&n| n > gpu_side) { return Err(Failure::Dimensions); }
                let texture = ctx.load_texture("raster-preview", decoded.image, TextureOptions::LINEAR);
                Ok(Picture {texture, bytes: decoded.bytes})
            }));
        }
    }

    fn ensure(&mut self, path: &Path, ctx: &egui::Context) {
        self.poll(ctx);
        if !self.entries.contains_key(path) {
            self.next = self.next.wrapping_add(1);
            self.entries.insert(path.into(), Entry { generation: self.next, stamp: None, ready: None });
        }
        if self.pending.is_some() || self.entries[path].ready.is_some() { return; }
        let generation = self.entries[path].generation;
        let cancel = Arc::new(AtomicBool::new(false));
        let (send, receiver) = mpsc::channel();
        let worker_path = path.to_owned();
        let worker_cancel = Arc::clone(&cancel);
        let ctx = ctx.clone();
        let side = ctx.input(|i| i.max_texture_side).min(MAX_SIDE as usize) as u32;
        let spawn = std::thread::Builder::new().name("raster-preview".into()).spawn(move || {
            let result = decode(&worker_path, side, &worker_cancel);
            // Cancellation after CPU decoding avoids leaving a full pixel buffer
            // queued in a closed tab. Only one worker may exist at a time.
            if !worker_cancel.load(Ordering::Relaxed) { let _ = send.send(result); }
            ctx.request_repaint();
        });
        match spawn {
            Ok(_) => self.pending = Some(Pending { path: path.into(), generation, cancel, receiver }),
            Err(error) => self.entries.get_mut(path).expect("entry").ready = Some(Err(Failure::Io(error))),
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui, theme: &Theme, path: &Path) {
        self.ensure(path, ui.ctx());
        let retry = ui.horizontal(|ui| {
            ui.add_space(12.0);
            match self.entries[path].ready.as_ref() {
                Some(Ok(picture)) => {
                    let [w, h] = picture.texture.resolution();
                    ui.label(RichText::new(format!("{} × {} px  ·  {:.1} KiB", w, h, picture.bytes as f64 / 1024.0)).color(theme.text_dim));
                }
                _ => { ui.label(RichText::new(path.file_name().unwrap_or_default().to_string_lossy()).color(theme.text_dim)); }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(12.0);
                ui.small_button(t("Reload")).clicked()
            }).inner
        }).inner;
        if retry {
            self.entries.remove(path);
            self.cancel_obsolete();
            ui.ctx().request_repaint();
            return;
        }
        ui.separator();
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, egui::Sense::hover());
        match self.entries[path].ready.as_ref() {
            Some(Ok(picture)) => {
                let size = fit(picture.texture.resolution_vec2(), (rect.size() - vec2(32.0, 32.0)).max(Vec2::ZERO));
                let target = Rect::from_center_size(rect.center(), size);
                if target.is_positive() {
                    // Bounded checker: scale cells for very large panels and paint
                    // only this image's rectangle, never the whole editor.
                    let painter = ui.painter().with_clip_rect(rect);
                    let base = theme.raised(theme.editor_bg, 0.07);
                    painter.rect_filled(target, 0.0, base);
                    let tile = 12.0_f32.max(size.x.max(size.y) / 32.0);
                    let alt = theme.raised(theme.editor_bg, 0.14);
                    for y in 0..((size.y / tile).ceil() as usize) {
                        for x in 0..((size.x / tile).ceil() as usize) {
                            if (x + y) % 2 == 0 {
                                let cell = Rect::from_min_size(target.min + vec2(x as f32 * tile, y as f32 * tile), vec2(tile, tile));
                                painter.rect_filled(cell.intersect(target), 0.0, alt);
                            }
                        }
                    }
                    painter.image(picture.texture.id(), target, Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                }
            }
            Some(Err(error)) => {
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(12.0)), |ui| {
                    ui.centered_and_justified(|ui| ui.label(crate::tr!("Cannot open {path}: {error}", path = path.file_name().unwrap_or_default().to_string_lossy(), error = error.detail())));
                });
            }
            None => {
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, t("Loading…"), egui::FontId::proportional(14.0), theme.text_dim);
                // Also wake when a cancelled or other pane's job is finishing.
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
    }
}

fn fit(image: Vec2, available: Vec2) -> Vec2 {
    if image.x <= 0.0 || image.y <= 0.0 { return Vec2::ZERO; }
    image * (available.x / image.x).min(available.y / image.y).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raster_preview_limits_and_static_formats() {
        let temp = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let png = temp.path().join("alpha.PNG");
        image::RgbaImage::from_pixel(40, 20, image::Rgba([255, 120, 0, 100])).save(&png).unwrap();
        let (_, result) = decode(&png, MAX_SIDE, &cancel);
        let decoded = result.unwrap();
        assert_eq!(decoded.image.resolution(), [40,20]);
        assert_eq!(decoded.image.pixels()[0].a(), 100);
        let jpeg = temp.path().join("sample.jpg");
        image::RgbImage::from_pixel(30, 10, image::Rgb([10, 80, 200])).save(&jpeg).unwrap();
        assert_eq!(decode(&jpeg, MAX_SIDE, &cancel).1.unwrap().image.resolution(), [30,10]);
        let bmp = temp.path().join("sample.bmp");
        image::RgbImage::from_pixel(20, 10, image::Rgb([0, 220, 10])).save(&bmp).unwrap();
        assert_eq!(decode(&bmp, MAX_SIDE, &cancel).1.unwrap().image.resolution(), [20,10]);
        assert!(matches!(decode(&png, 16, &cancel).1, Err(Failure::Dimensions)));
        assert!(!supported(Path::new("sample.svg")));
        assert!(!supported(Path::new("sample.gif")));
        let bad = temp.path().join("bad.png");
        fs::write(&bad, b"not an image").unwrap();
        assert!(matches!(decode(&bad, MAX_SIDE, &cancel).1, Err(Failure::Invalid)));
        let oversized = temp.path().join("huge.png");
        fs::File::create(&oversized).unwrap().set_len(MAX_ENCODED + 1).unwrap();
        assert!(matches!(decode(&oversized, MAX_SIDE, &cancel).1, Err(Failure::TooLarge)));
        cancel.store(true, Ordering::Relaxed);
        assert!(matches!(decode(&png, MAX_SIDE, &cancel).1, Err(Failure::Cancelled)));
    }

    #[test]
    fn jpeg_exif_orientations_preserve_pixels_and_swap_dimensions_when_needed() {
        use image::{ImageEncoder, codecs::jpeg::JpegEncoder};

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("orientation.jpg");
        let cancel = AtomicBool::new(false);
        // Six distinct grayscale pixels in a non-square image. Use the same
        // encoder for all cases, then compare decoded pixels rather than the
        // pre-encoding values (JPEG is lossy even at quality 100).
        let fixture = image::RgbImage::from_fn(3, 2, |x, y| {
            image::Rgb([20 + ((3 * y + x) * 40) as u8; 3])
        });
        let encode = |orientation: Option<u8>| {
            let mut bytes = Vec::new();
            let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 100);
            if let Some(value) = orientation {
                // Little-endian TIFF, one SHORT orientation tag, no next IFD.
                let exif = vec![
                    b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0,
                    0x12, 0x01, 3, 0, 1, 0, 0, 0, value, 0, 0, 0, 0, 0, 0, 0,
                ];
                encoder.set_exif_metadata(exif).unwrap();
            }
            encoder.encode(fixture.as_raw(), 3, 2, image::ExtendedColorType::Rgb8).unwrap();
            fs::write(&path, &bytes).unwrap();
            let decoded = decode(&path, MAX_SIDE, &cancel).1.unwrap();
            assert_eq!(decoded.bytes, bytes.len() as u64);
            assert_eq!(fs::read(&path).unwrap(), bytes);
            decoded.image
        };
        let original = encode(None);
        assert_eq!(original.resolution(), [3, 2]);
        let orig = original.pixels();
        for (i, c) in orig.iter().enumerate() {
            assert!(!orig[..i].contains(c), "fixture pixels must be distinct");
        }
        // Independently list the expected row-major order (no production
        // coordinate math reused in the oracle).
        let cases = [
            (1, [3, 2], [0, 1, 2, 3, 4, 5]),
            (2, [3, 2], [2, 1, 0, 5, 4, 3]),
            (3, [3, 2], [5, 4, 3, 2, 1, 0]),
            (4, [3, 2], [3, 4, 5, 0, 1, 2]),
            (5, [2, 3], [0, 3, 1, 4, 2, 5]),
            (6, [2, 3], [3, 0, 4, 1, 5, 2]),
            (7, [2, 3], [5, 2, 4, 1, 3, 0]),
            (8, [2, 3], [2, 5, 1, 4, 0, 3]),
        ];
        for (orientation, size, order) in cases {
            let actual = encode(Some(orientation));
            let expected = order.map(|index| orig[index]);
            assert_eq!(actual.resolution(), size, "orientation {orientation}");
            assert_eq!(actual.pixels(), &expected, "orientation {orientation}");
        }
        assert_eq!(encode(Some(0)).pixels(), orig); // invalid tag falls back to identity
        encode(Some(6));
        assert!(matches!(decode(&path, 2, &cancel).1, Err(Failure::Dimensions)));
    }

    #[test]
    fn raster_worker_discards_hidden_state_and_reloads_changed_file() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first.png");
        let second = temp.path().join("second.png");
        let make = |path: &Path, width| image::RgbaImage::from_pixel(width, 10, image::Rgba([1, 2, 3, 255])).save(path).unwrap();
        make(&first, 20);
        make(&second, 30);
        let ctx = egui::Context::default();
        let mut previews = ImagePreviews::default();
        let settle = |previews: &mut ImagePreviews, path: &Path| {
            for _ in 0..100 {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    previews.ensure(path, ui.ctx());
                });
                output.textures_delta.clear();
                if previews.entries.get(path).is_some_and(|e| e.ready.is_some()) { return; }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("preview worker did not finish");
        };
        // The old generation may still be decoding while selection changes.
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| previews.ensure(&first, ui.ctx()));
        output.textures_delta.clear();
        previews.retain(|p| p == second);
        settle(&mut previews, &second);
        assert!(!previews.entries.contains_key(&first));
        let entry = &previews.entries[&second];
        assert_eq!(entry.ready.as_ref().unwrap().as_ref().unwrap().texture.resolution(), [30, 10]);
        let generation = entry.generation;
        settle(&mut previews, &second);
        assert_eq!(previews.entries[&second].generation, generation);
        make(&second, 45);
        assert!(previews.invalidate_changed());
        settle(&mut previews, &second);
        assert_eq!(previews.entries[&second].ready.as_ref().unwrap().as_ref().unwrap().texture.resolution(), [45, 10]);
        assert_ne!(previews.entries[&second].generation, generation);
        previews.retain(|_| false);
        assert!(previews.entries.is_empty());
        assert!(previews.pending.is_none());
    }

    #[test]
    fn raster_replacement_with_same_length_and_mtime_invalidates_preview() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("picture.bmp");
        let replacement = temp.path().join("replacement.bmp");
        let old_color = [240, 30, 10];
        let new_color = [10, 30, 240];
        for (name, color) in [(&path, old_color), (&replacement, new_color)] {
            image::RgbImage::from_pixel(4, 4, image::Rgb(color)).save(name).unwrap();
        }
        let before = Stamp::path(&path).unwrap();
        #[cfg(windows)]
        if before.identity.is_none() || Stamp::path(&replacement).unwrap().identity.is_none() {
            // This optional native identity is unavailable on some filesystems.
            // The ordinary length/mtime test still covers their fallback.
            return;
        }
        let ctx = egui::Context::default();
        let mut previews = ImagePreviews::default();
        let settle = |previews: &mut ImagePreviews| {
            for _ in 0..100 {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| previews.ensure(&path, ui.ctx()));
                output.textures_delta.clear();
                if previews.entries.get(&path).is_some_and(|e| e.ready.is_some()) { return; }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("preview worker did not finish");
        };
        settle(&mut previews);
        let generation = previews.entries[&path].generation;
        assert!(previews.entries[&path].ready.as_ref().unwrap().is_ok());
        let time = fs::metadata(&path).unwrap().modified().unwrap();
        fs::OpenOptions::new().write(true).open(&replacement).unwrap().set_modified(time).unwrap();
        fs::remove_file(&path).unwrap();
        fs::rename(&replacement, &path).unwrap();
        let after = Stamp::path(&path).unwrap();
        assert_eq!((after.bytes, after.modified), (before.bytes, before.modified));
        assert_ne!(after, before);
        assert!(previews.invalidate_changed());
        settle(&mut previews);
        assert_ne!(previews.entries[&path].generation, generation);
        assert!(previews.entries[&path].ready.as_ref().unwrap().is_ok());
        assert_eq!(decode(&path, MAX_SIDE, &AtomicBool::new(false)).1.unwrap().image.pixels()[0],
            egui::Color32::from_rgb(new_color[0], new_color[1], new_color[2]));
    }

    #[test]
    fn raster_fit_preserves_aspect_ratio_without_upscaling() {
        assert_eq!(fit(vec2(200.0, 100.0), vec2(80.0, 200.0)), vec2(80.0, 40.0));
        assert_eq!(fit(vec2(200.0, 100.0), vec2(1000.0, 1000.0)), vec2(200.0, 100.0));
        assert_eq!(fit(vec2(200.0, 100.0), Vec2::ZERO), Vec2::ZERO);
    }
}
