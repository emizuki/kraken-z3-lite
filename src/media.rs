use std::borrow::Cow;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{Arc, Mutex};

use gif::{DecodeOptions, DisposalMethod, Encoder, Frame, Repeat};
use image::metadata::Orientation;
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, Rgba, RgbaImage, imageops,
};
use image_webp::WebPDecoder;
use serde::{Deserialize, Serialize};

const SIDE: u32 = 320;
const BLACK: Rgba<u8> = Rgba([0, 0, 0, 255]);
const MAX_BYTES: usize = 60 * 1024 * 1024;
const MAX_ALLOC: usize = 128 * 1024 * 1024;
const MAX_FRAMES: usize = 4096;
const TOO_LARGE: &str = "The image exceeds 60 MiB.";
const TOO_LONG: &str = "The animation is too long or has too many pixels.";
const INVALID: &str = "The image is corrupt or incomplete.";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub zoom: f32,
    pub x: f32,
    pub y: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            x: 0.0,
            y: 0.0,
        }
    }
}

pub struct Media(Source);

enum Source {
    Still(RgbaImage),
    Animated(Box<Animation>),
}

// Keep the compressed input, a timeline and one decoder, not a movie's worth of RGBA.
// Export gets its own cursor so it never rewinds or blocks the live preview.
struct Animation {
    bytes: Bytes,
    ends: Vec<u64>,
    preview: Mutex<Playback>,
}

#[derive(Clone)]
struct Bytes(Arc<Vec<u8>>);

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

fn check_size(w: u32, h: u32, animation: bool) -> Result<(), String> {
    let limit = if animation { 8_500_000 } else { 25_000_000 };
    if w == 0 || h == 0 || w > 16384 || h > 16384 || u64::from(w) * u64::from(h) > limit {
        return Err("Invalid or oversized image dimensions.".into());
    }
    Ok(())
}

impl Media {
    pub fn load(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("Could not open image: {e}"))?;
        let len = file
            .metadata()
            .map_err(|e| format!("Could not read image: {e}"))?
            .len();
        if len > MAX_BYTES as u64 {
            return Err(TOO_LARGE.into());
        }
        let mut bytes = Vec::with_capacity(len as usize);
        file.take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Could not read image: {e}"))?;
        Self::decode(Cow::Owned(bytes))
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self, String> {
        Self::decode(Cow::Borrowed(data))
    }

    fn decode(data: Cow<'_, [u8]>) -> Result<Self, String> {
        if data.len() > MAX_BYTES {
            return Err(TOO_LARGE.into());
        }
        match image::guess_format(&data) {
            Ok(format @ (ImageFormat::Png | ImageFormat::Jpeg)) => {
                let mut limits = Limits::default();
                limits.max_image_width = Some(16384);
                limits.max_image_height = Some(16384);
                limits.max_alloc = Some(MAX_ALLOC as u64);
                let mut reader = ImageReader::with_format(Cursor::new(data.as_ref()), format);
                reader.limits(limits);
                let mut decoder = reader.into_decoder().map_err(|_| INVALID)?;
                let (w, h) = decoder.dimensions();
                check_size(w, h, false)?;
                if decoder.total_bytes() > MAX_ALLOC as u64 {
                    return Err("The image requires too much memory.".into());
                }
                let orientation = decoder.orientation().map_err(|_| INVALID)?;
                let mut image = DynamicImage::from_decoder(decoder).map_err(|_| INVALID)?;
                image.apply_orientation(orientation);
                let mut pixels = image.into_rgba8();
                flatten(&mut pixels);
                Ok(Self::still(pixels))
            }
            Ok(ImageFormat::Gif | ImageFormat::WebP) => {
                let bytes = Bytes(Arc::new(data.into_owned()));
                let mut player = Playback::open(&bytes)?;
                let pixels = u64::from(player.canvas.width()) * u64::from(player.canvas.height());
                let mut ends = Vec::new();
                let mut elapsed = 0;
                // Validate every frame before exposing infallible random access to the UI.
                while let Some(delay) = player.advance()? {
                    if player.count > MAX_FRAMES || pixels * player.count as u64 > 512_000_000 {
                        return Err(TOO_LONG.into());
                    }
                    // Zero specifies no waiting time. Give untimed animations a usable cadence.
                    elapsed += if delay == 0 { 100 } else { delay };
                    ends.push(elapsed);
                }
                match ends.len() {
                    0 => Err(INVALID.into()),
                    1 => Ok(Self::still(player.canvas)),
                    _ => Ok(Self(Source::Animated(Box::new(Animation {
                        bytes,
                        ends,
                        preview: Mutex::new(player),
                    })))),
                }
            }
            _ => Err("Choose a PNG, JPEG, GIF or WebP file.".into()),
        }
    }

    fn still(mut image: RgbaImage) -> Self {
        // At 4× zoom the shorter edge spans 1280 LCD pixels. Retain the whole panorama.
        let (w, h) = image.dimensions();
        let short = w.min(h);
        if short > SIDE * 4 {
            image = imageops::thumbnail(&image, w * SIDE * 4 / short, h * SIDE * 4 / short);
        }
        Self(Source::Still(image))
    }

    pub fn animated(&self) -> bool {
        matches!(self.0, Source::Animated(_))
    }

    pub fn duration_ms(&self) -> u64 {
        match &self.0 {
            Source::Still(_) => 0,
            Source::Animated(anim) => *anim.ends.last().unwrap(),
        }
    }

    pub fn render(&self, transform: Transform, at_ms: u64) -> (Vec<u8>, u64) {
        match &self.0 {
            Source::Still(image) => (edit(image, transform), u64::MAX),
            Source::Animated(anim) => {
                let t = at_ms % self.duration_ms();
                let index = anim.ends.partition_point(|&end| end <= t);
                let mut player = anim.preview.lock().unwrap();
                // All reads below replay exactly the immutable bytes validated at load time.
                if player.count > index + 1 {
                    player.rewind(&anim.bytes).unwrap();
                }
                while player.count <= index {
                    player.advance().unwrap().unwrap();
                }
                (edit(&player.canvas, transform), anim.ends[index] - t)
            }
        }
    }

    pub fn encode_gif(&self, transform: Transform, turns: u8) -> Result<Vec<u8>, String> {
        let error = |_| "Could not encode the GIF.".to_owned();
        let mut writer = Encoder::new(Vec::new(), SIDE as u16, SIDE as u16, &[]).map_err(error)?;
        writer.set_repeat(Repeat::Infinite).map_err(error)?;
        let mut previous = Vec::new();
        let mut patch = Vec::new();
        let mut written_cs = 0;
        let mut write = |image: &RgbaImage, end_ms: u64| -> Result<(), String> {
            let mut current = rotate(edit(image, transform), turns);
            let mut frame = delta(&mut current, &previous, &mut patch);
            // Round cumulative WebP timestamps, not each delay, to avoid drift.
            let end_cs = ((end_ms + 5) / 10).max(written_cs + 1);
            let mut delay = end_cs - written_cs;
            loop {
                frame.delay = delay.min(u16::MAX as u64) as u16;
                writer.write_frame(&frame).map_err(error)?;
                if writer.get_ref().len() >= MAX_BYTES {
                    return Err("The edited GIF exceeds 60 MiB.".into());
                }
                delay -= u64::from(frame.delay);
                if delay == 0 {
                    break;
                }
            }
            written_cs = end_cs;
            previous = current;
            Ok(())
        };
        match &self.0 {
            Source::Still(image) => write(image, 0)?,
            Source::Animated(anim) => {
                let mut player = Playback::open(&anim.bytes)?;
                for &end in &anim.ends {
                    player.advance()?.ok_or(INVALID)?;
                    write(&player.canvas, end)?;
                }
            }
        }
        writer.into_inner().map_err(error)
    }
}

struct Playback {
    decoder: Decoder,
    canvas: RgbaImage,
    count: usize,
}

enum Decoder {
    Gif {
        reader: gif::Decoder<Cursor<Bytes>>,
        indices: Vec<u8>,
        restore: Vec<u8>,
    },
    WebP {
        reader: WebPDecoder<Cursor<Bytes>>,
        orientation: Orientation,
    },
}

fn gif_reader(bytes: &Bytes) -> Result<gif::Decoder<Cursor<Bytes>>, String> {
    let mut options = DecodeOptions::new();
    options.check_frame_consistency(true);
    options
        .read_info(Cursor::new(bytes.clone()))
        .map_err(|_| INVALID.into())
}

impl Playback {
    fn open(bytes: &Bytes) -> Result<Self, String> {
        let (decoder, canvas) = if bytes.as_ref().starts_with(b"GIF") {
            let reader = gif_reader(bytes)?;
            let (w, h) = (u32::from(reader.width()), u32::from(reader.height()));
            check_size(w, h, true)?;
            let canvas = RgbaImage::from_pixel(w, h, BLACK);
            (
                Decoder::Gif {
                    reader,
                    indices: Vec::new(),
                    restore: Vec::new(),
                },
                canvas,
            )
        } else {
            let mut reader = WebPDecoder::new(Cursor::new(bytes.clone())).map_err(|_| INVALID)?;
            reader.set_memory_limit(MAX_ALLOC);
            let (w, h) = reader.dimensions();
            check_size(w, h, reader.is_animated())?;
            let exif = reader.exif_metadata().map_err(|_| INVALID)?;
            let orientation = exif
                .as_deref()
                .and_then(Orientation::from_exif_chunk)
                .unwrap_or(Orientation::NoTransforms);
            (
                Decoder::WebP {
                    reader,
                    orientation,
                },
                RgbaImage::new(w, h),
            )
        };
        Ok(Self {
            decoder,
            canvas,
            count: 0,
        })
    }

    fn rewind(&mut self, bytes: &Bytes) -> Result<(), String> {
        self.count = 0;
        match &mut self.decoder {
            Decoder::Gif { reader, .. } => {
                *reader = gif_reader(bytes)?;
                self.canvas.pixels_mut().for_each(|pixel| *pixel = BLACK);
            }
            Decoder::WebP { reader, .. } => reader.reset_animation(),
        }
        Ok(())
    }

    fn advance(&mut self) -> Result<Option<u64>, String> {
        let delay = match &mut self.decoder {
            Decoder::Gif {
                reader,
                indices,
                restore,
            } => {
                let previous = reader
                    .current_frame_info()
                    .map(|f| (f.dispose, Rect::of(f)));
                let Some(frame) = reader.next_frame_info().map_err(|_| INVALID)? else {
                    return Ok(None);
                };
                let rect = Rect::of(frame);
                if rect.w == 0 || rect.h == 0 {
                    return Err(INVALID.into());
                }
                let transparent = frame.transparent;
                let save = frame.dispose == DisposalMethod::Previous;
                let delay = u64::from(frame.delay) * 10;
                let len = rect.w * rect.h;
                if indices.len() < len {
                    indices.resize(len, 0);
                }
                reader
                    .read_into_buffer(&mut indices[..len])
                    .map_err(|_| INVALID)?;
                let palette = reader.palette().map_err(|_| INVALID)?;
                // Dispose only after a successor exists. Transparent GIF pixels leave the
                // previous composite untouched; transparent background is black on the LCD.
                if let Some((method, area)) = previous {
                    match method {
                        DisposalMethod::Background => {
                            for row in area.rows(&mut self.canvas) {
                                row.chunks_exact_mut(4)
                                    .for_each(|p| p.copy_from_slice(&BLACK.0));
                            }
                        }
                        DisposalMethod::Previous => {
                            for (row, saved) in area
                                .rows(&mut self.canvas)
                                .zip(restore.chunks_exact(area.w * 4))
                            {
                                row.copy_from_slice(saved);
                            }
                        }
                        _ => {}
                    }
                }
                if save {
                    restore.clear();
                    restore.reserve(len * 4);
                }
                for (row, input) in rect
                    .rows(&mut self.canvas)
                    .zip(indices.chunks_exact(rect.w))
                {
                    if save {
                        restore.extend_from_slice(row);
                    }
                    for (pixel, &index) in row.chunks_exact_mut(4).zip(input) {
                        if Some(index) != transparent {
                            let start = usize::from(index) * 3;
                            pixel[..3]
                                .copy_from_slice(palette.get(start..start + 3).ok_or(INVALID)?);
                        }
                    }
                }
                delay
            }
            Decoder::WebP {
                reader,
                orientation,
            } => {
                let animated = reader.is_animated();
                let frames = if animated {
                    reader.num_frames() as usize
                } else {
                    1
                };
                if self.count == frames {
                    return Ok(None);
                }
                let len = reader.output_buffer_size().ok_or(INVALID)?;
                let buffer = &mut self.canvas.as_mut()[..len];
                let delay = if animated {
                    reader.read_frame(buffer).map_err(|_| INVALID)?
                } else {
                    reader.read_image(buffer).map_err(|_| INVALID)?;
                    0
                };
                if reader.has_alpha() {
                    flatten(&mut self.canvas);
                } else {
                    // Expand RGB backwards in the output allocation.
                    let pixels = self.canvas.as_mut();
                    for i in (0..len / 3).rev() {
                        pixels.copy_within(3 * i..3 * i + 3, 4 * i);
                        pixels[4 * i + 3] = 255;
                    }
                }
                if *orientation != Orientation::NoTransforms {
                    let (w, h) = reader.dimensions();
                    let raw = std::mem::take(&mut self.canvas).into_raw();
                    let mut image =
                        DynamicImage::ImageRgba8(RgbaImage::from_raw(w, h, raw).unwrap());
                    image.apply_orientation(*orientation);
                    self.canvas = image.into_rgba8();
                }
                u64::from(delay)
            }
        };
        self.count += 1;
        Ok(Some(delay))
    }
}

#[derive(Clone, Copy)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Rect {
    fn of(frame: &Frame<'_>) -> Self {
        Self {
            x: frame.left.into(),
            y: frame.top.into(),
            w: frame.width.into(),
            h: frame.height.into(),
        }
    }

    fn rows(self, canvas: &mut RgbaImage) -> impl Iterator<Item = &mut [u8]> {
        let stride = canvas.width() as usize * 4;
        canvas
            .as_mut()
            .chunks_exact_mut(stride)
            .skip(self.y)
            .take(self.h)
            .map(move |row| &mut row[self.x * 4..(self.x + self.w) * 4])
    }
}

fn flatten(image: &mut RgbaImage) {
    for Rgba([r, g, b, a]) in image.pixels_mut() {
        if *a != 255 {
            for c in [r, g, b] {
                *c = ((u16::from(*c) * u16::from(*a) + 127) / 255) as u8;
            }
            *a = 255;
        }
    }
}

fn edit(image: &RgbaImage, transform: Transform) -> Vec<u8> {
    let (w, h) = image.dimensions();
    let short = w.min(h);
    if transform == Transform::default() && short >= SIDE && w.abs_diff(h).is_multiple_of(2) {
        let view = imageops::crop_imm(image, (w - short) / 2, (h - short) / 2, short, short);
        return if short == SIDE {
            view.to_image().into_raw()
        } else {
            imageops::thumbnail(&*view, SIDE, SIDE).into_raw()
        };
    }
    let step = short as f32 / (SIDE as f32 * transform.zoom.clamp(0.25, 4.0));
    let cx = (SIDE - 1) as f32 * 0.5 + transform.x;
    let cy = (SIDE - 1) as f32 * 0.5 + transform.y;
    RgbaImage::from_fn(SIDE, SIDE, |x, y| {
        let u = 0.5 + (x as f32 - cx) * step / w as f32;
        let v = 0.5 + (y as f32 - cy) * step / h as f32;
        imageops::sample_bilinear(image, u, v).unwrap_or(BLACK)
    })
    .into_raw()
}

/// Rotate in clockwise 30° steps about the center of the finished LCD frame.
pub fn rotate(rgba: Vec<u8>, turns: u8) -> Vec<u8> {
    let turns = turns % 12;
    if turns == 0 {
        return rgba;
    }
    let mut image = RgbaImage::from_raw(SIDE, SIDE, rgba).expect("320×320 RGBA");
    match turns {
        3 => imageops::rotate90(&image),
        6 => {
            imageops::rotate180_in_place(&mut image);
            image
        }
        9 => imageops::rotate270(&image),
        _ => {
            let (sin, cos) = (f32::from(turns) * std::f32::consts::FRAC_PI_6).sin_cos();
            let center = (SIDE - 1) as f32 * 0.5;
            RgbaImage::from_fn(SIDE, SIDE, |x, y| {
                let (x, y) = (x as f32 - center, y as f32 - center);
                let u = 0.5 + (x * cos + y * sin) / SIDE as f32;
                let v = 0.5 + (y * cos - x * sin) / SIDE as f32;
                imageops::sample_bilinear(&image, u, v).unwrap_or(BLACK)
            })
        }
    }
    .into_raw()
}

// Encode just the changed rectangle, keeping previous pixels outside it. Even
// identical frames carry their own delay, so use a single pixel in that case.
fn delta(current: &mut [u8], previous: &[u8], patch: &mut Vec<u8>) -> Frame<'static> {
    let side = SIDE as usize;
    let (mut left, mut top, mut right, mut bottom) = (0, 0, side, side);
    if !previous.is_empty() {
        (left, top, right, bottom) = (side, side, 0, 0);
        let rows = current
            .chunks_exact(side * 4)
            .zip(previous.chunks_exact(side * 4));
        for (y, (row, last)) in rows.enumerate() {
            if row == last {
                continue;
            }
            top = top.min(y);
            bottom = y + 1;
            let paired = row.chunks_exact(4).zip(last.chunks_exact(4));
            left = left.min(paired.clone().position(|(a, b)| a != b).unwrap());
            right = right.max(side - paired.rev().position(|(a, b)| a != b).unwrap());
        }
        if bottom == 0 {
            (left, top, right, bottom) = (0, 0, 1, 1);
        }
    }
    let rows = &mut current[top * side * 4..bottom * side * 4];
    let pixels = if right - left == side {
        rows
    } else {
        patch.clear();
        for row in rows.chunks_exact(side * 4) {
            patch.extend_from_slice(&row[left * 4..right * 4]);
        }
        patch.as_mut_slice()
    };
    let mut frame =
        Frame::from_rgba_speed((right - left) as u16, (bottom - top) as u16, pixels, 10);
    frame.left = left as u16;
    frame.top = top as u16;
    frame.dispose = DisposalMethod::Keep;
    frame
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ExtendedColorType, ImageEncoder};

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn pixel(image: &[u8], x: usize, y: usize) -> [u8; 4] {
        let offset = 4 * (y * SIDE as usize + x);
        image[offset..offset + 4].try_into().unwrap()
    }

    #[test]
    fn cover_pan_zoom_and_alpha() {
        let source = RgbaImage::from_fn(640, 320, |x, _| {
            Rgba(match x / 160 {
                0 => BLUE,
                1 => [255, 0, 0, 128],
                2 => GREEN,
                _ => RED,
            })
        });
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&source, 640, 320, ExtendedColorType::Rgba8)
            .unwrap();
        let media = Media::from_bytes(&png).unwrap();
        assert!(!media.animated());
        let (image, delay) = media.render(Transform::default(), 17);
        assert_eq!(delay, u64::MAX);
        assert_eq!(image.len(), 320 * 320 * 4);
        assert_eq!(pixel(&image, 0, 0), [128, 0, 0, 255]);
        assert_eq!(pixel(&image, 319, 319), GREEN);

        let (image, _) = media.render(
            Transform {
                zoom: 0.5,
                x: 20.0,
                y: 10.0,
            },
            0,
        );
        assert_eq!(pixel(&image, 19, 90), BLACK.0);
        assert_eq!(pixel(&image, 20, 89), BLACK.0);
        assert_eq!(pixel(&image, 20, 90), BLUE);
        assert_eq!(pixel(&image, 319, 249), RED);
        assert_eq!(pixel(&image, 319, 250), BLACK.0);
    }

    #[test]
    fn jpeg_exif_before_edit() {
        let mut data = Vec::new();
        let mut writer = image::codecs::jpeg::JpegEncoder::new(&mut data);
        // Little-endian TIFF with a single Orientation=6 tag.
        writer
            .set_exif_metadata(vec![
                73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
            ])
            .unwrap();
        let source = image::RgbImage::from_fn(32, 32, |x, _| {
            image::Rgb(if x < 16 { [255, 0, 0] } else { [0, 0, 255] })
        });
        writer.encode_image(&source).unwrap();
        let (image, _) = Media::from_bytes(&data)
            .unwrap()
            .render(Transform::default(), 0);
        assert!(pixel(&image, 300, 10)[0] > 240);
        assert!(pixel(&image, 10, 300)[2] > 240);
    }

    #[test]
    fn clockwise_rotation_shuffles_alpha_and_interpolates_between_steps() {
        let mut source =
            RgbaImage::from_fn(SIDE, SIDE, |x, _| Rgba(if x >= 160 { RED } else { BLUE }));
        let marker = [12, 34, 56, 78];
        source.put_pixel(10, 30, Rgba(marker));
        for (turns, x, y) in [(3, 289, 10), (6, 309, 289), (9, 30, 309)] {
            assert_eq!(pixel(&rotate(source.to_vec(), turns), x, y), marker);
        }
        let image = rotate(source.into_raw(), 1);
        assert_eq!(pixel(&image, 130, 240), RED);
        assert_eq!(pixel(&image, 180, 90), BLUE);
        let edge = pixel(&image, 160, 159);
        assert!((170..180).contains(&edge[0]) && (75..85).contains(&edge[2]));
    }

    fn animation() -> Vec<u8> {
        let palette = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let mut writer = Encoder::new(Vec::new(), 320, 320, &palette).unwrap();
        for (x, y, w, h, color, delay, dispose) in [
            (0, 0, 320, 320, 0, 3, DisposalMethod::Keep),
            (32, 8, 40, 32, 1, 9, DisposalMethod::Previous),
            (290, 290, 20, 20, 2, 2, DisposalMethod::Background),
            (10, 20, 1, 1, 3, 7, DisposalMethod::Keep),
        ] {
            let mut indices = vec![color; usize::from(w) * usize::from(h)];
            if color == 1 {
                indices[1] = 3;
            }
            let mut frame = Frame::from_indexed_pixels(w, h, indices, (color == 1).then_some(3));
            frame.left = x;
            frame.top = y;
            frame.delay = delay;
            frame.dispose = dispose;
            writer.write_frame(&frame).unwrap();
        }
        writer.into_inner().unwrap()
    }

    #[test]
    fn compositing_seeking_timing_and_rotated_gif_export() {
        let media = Media::from_bytes(&animation()).unwrap();
        let transform = Transform::default();
        assert!(media.animated());
        assert_eq!(media.duration_ms(), 210);
        let (green, remaining) = media.render(transform, 30);
        assert_eq!(remaining, 90);
        assert_eq!(pixel(&green, 32, 8), GREEN);
        assert_eq!(pixel(&green, 33, 8), RED);
        let (blue, remaining) = media.render(transform, 139);
        assert_eq!(remaining, 1);
        assert_eq!(pixel(&blue, 32, 8), RED);
        assert_eq!(pixel(&blue, 300, 299), BLUE);
        assert_eq!(pixel(&media.render(transform, 140).0, 300, 299), BLACK.0);
        let (first, remaining) = media.render(transform, 219);
        assert_eq!(remaining, 21);
        assert_eq!(pixel(&first, 10, 20), RED);

        let bytes = media
            .encode_gif(
                Transform {
                    x: 12.0,
                    y: 5.0,
                    ..transform
                },
                3,
            )
            .unwrap();
        let decoder = gif::Decoder::new(&bytes[..]).unwrap();
        assert_eq!((decoder.width(), decoder.height()), (320, 320));
        assert_eq!(decoder.repeat(), Repeat::Infinite);
        let delays: Vec<_> = decoder.into_iter().map(|f| f.unwrap().delay).collect();
        assert_eq!(delays, [3, 9, 2, 7]);
        let exported = Media::from_bytes(&bytes).unwrap();
        let (second, _) = exported.render(transform, 30);
        assert_eq!(pixel(&second, 306, 44), GREEN);
        assert_eq!(pixel(&second, 306, 45), RED);
        assert_eq!(pixel(&second, 0, 0), BLACK.0);
    }

    #[test]
    fn webp_frames_keep_millisecond_timing_until_gif_export() {
        fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
            out.extend_from_slice(tag);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(body);
            if body.len() % 2 == 1 {
                out.push(0);
            }
        }
        let mut file = b"RIFF\0\0\0\0WEBP".to_vec();
        chunk(&mut file, b"VP8X", &[2, 0, 0, 0, 1, 0, 0, 1, 0, 0]);
        chunk(&mut file, b"ANIM", &[0; 6]);
        for (color, delay) in [(RED, 36), (GREEN, 46)] {
            let mut still = Vec::new();
            image::codecs::webp::WebPEncoder::new_lossless(&mut still)
                .encode(&color[..3].repeat(4), 2, 2, ExtendedColorType::Rgb8)
                .unwrap();
            let mut frame = vec![0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, delay, 0, 0, 2];
            frame.extend_from_slice(&still[12..]);
            chunk(&mut file, b"ANMF", &frame);
        }
        let len = (file.len() - 8) as u32;
        file[4..8].copy_from_slice(&len.to_le_bytes());
        let media = Media::from_bytes(&file).unwrap();
        assert_eq!(media.duration_ms(), 82);
        let transform = Transform::default();
        assert_eq!(pixel(&media.render(transform, 36).0, 0, 0), GREEN);
        assert_eq!(pixel(&media.render(transform, 82).0, 0, 0), RED);
        let gif = media.encode_gif(transform, 0).unwrap();
        let delays: Vec<_> = gif::Decoder::new(&gif[..])
            .unwrap()
            .into_iter()
            .map(|f| f.unwrap().delay)
            .collect();
        assert_eq!(delays, [4, 4]);
    }

    #[test]
    fn rejects_truncated_frames_and_oversized_canvas() {
        let mut gif = animation();
        assert!(Media::from_bytes(&gif[..gif.len() - 5]).is_err());
        gif[6..10].fill(255);
        assert!(Media::from_bytes(&gif).is_err());
    }
}
