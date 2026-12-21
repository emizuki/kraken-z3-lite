use crate::{
    device::Status,
    project::{Layout, Metric, Mode, Page, SIZE, StockFace, Style},
    stats::Stats,
};
use std::{f32::consts::TAU, sync::LazyLock};
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LinearGradient, Paint, Path, PathBuilder, Pixmap,
    Point, SpreadMode, Stroke, Transform,
};
use ttf_parser::{Face, OutlineBuilder};
use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

#[derive(Default)]
pub struct Readings {
    pub pc: Stats,
    pub cooler: Option<Status>,
}

impl Readings {
    fn value(&self, m: Metric) -> Option<f32> {
        match m {
            Metric::Liquid => self.cooler.map(|s| s.liquid),
            Metric::Pump => self.cooler.map(|s| s.pump as f32),
            Metric::Fan => self.cooler.map(|s| s.fan as f32),
            Metric::CpuLoad => self.pc.cpu_load,
            Metric::GpuLoad => self.pc.gpu_load,
            Metric::CpuTemp => self.pc.cpu_temp,
            Metric::GpuTemp => self.pc.gpu_temp,
            Metric::CpuClock => self.pc.cpu_mhz,
            Metric::GpuClock => self.pc.gpu_mhz,
            Metric::Ram => self.pc.ram_load,
        }
    }
    pub fn missing(&self, page: &Page) -> Option<&'static str> {
        page.metrics()
            .iter()
            .copied()
            .find(|&m| self.value(m).is_none())
            .map(|m| match m {
                Metric::CpuTemp => "CPU temperature requires Shared Memory Support in HWiNFO64.",
                Metric::Liquid | Metric::Pump | Metric::Fan => "Kraken sensor data is unavailable.",
                _ => "The selected sensor is not reporting data.",
            })
    }
}

fn color(rgb: u32) -> Color {
    Color::from_rgba8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255)
}
fn brush(rgb: u32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color(rgb));
    p
}
fn gradient(from: Point, to: Point, [a, b]: [u32; 2]) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.shader = LinearGradient::new(
        from,
        to,
        vec![
            GradientStop::new(0., color(a)),
            GradientStop::new(1., color(b)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap();
    paint
}
fn horizontal(colors: [u32; 2]) -> Paint<'static> {
    gradient(
        Point::from_xy(0., 0.),
        Point::from_xy(SIZE as f32, 0.),
        colors,
    )
}
fn metric_info(m: Metric) -> (&'static str, &'static str, f32) {
    match m {
        Metric::CpuTemp => ("CPU", "°C", 100.),
        Metric::GpuTemp => ("GPU", "°C", 100.),
        Metric::Liquid => ("LIQUID", "°C", 60.),
        Metric::CpuLoad => ("CPU", "%", 100.),
        Metric::GpuLoad => ("GPU", "%", 100.),
        Metric::Ram => ("RAM", "%", 100.),
        Metric::CpuClock => ("CPU", "MHz", 6000.),
        Metric::GpuClock => ("GPU", "MHz", 3000.),
        Metric::Pump => ("PUMP", "RPM", 3000.),
        Metric::Fan => ("FAN", "RPM", 2500.),
    }
}
fn polar(turn: f32, r: f32) -> (f32, f32) {
    let (s, c) = (TAU * turn).sin_cos();
    (160. + s * r, 160. - c * r)
}

struct Glyphs {
    paths: PathBuilder,
    x: f32,
}
impl OutlineBuilder for Glyphs {
    fn move_to(&mut self, x: f32, y: f32) {
        self.paths.move_to(x + self.x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.paths.line_to(x + self.x, y);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.paths.quad_to(a + self.x, b, x + self.x, y);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.paths
            .cubic_to(a + self.x, b, c + self.x, d, x + self.x, y);
    }
    fn close(&mut self) {
        self.paths.close();
    }
}

struct Canvas<'a> {
    pixels: Pixmap,
    font: Face<'static>,
    style: &'a Style,
}
impl<'a> Canvas<'a> {
    fn new(style: &'a Style, mode: Mode) -> Result<Self, String> {
        static FONT: LazyLock<Vec<u8>> = LazyLock::new(|| {
            let root = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
            std::fs::read(std::path::Path::new(&root).join("Fonts/segoeuib.ttf"))
                .unwrap_or_default()
        });
        let font = if mode == Mode::Stock {
            Face::parse(include_bytes!("../assets/KrakenDisplay.otf"), 0)
                .map_err(|_| "Invalid embedded LCD typeface.")?
        } else {
            Face::parse(&FONT, 0).map_err(|_| "Segoe UI Bold is unavailable.")?
        };
        let mut pixels = Pixmap::new(SIZE, SIZE).unwrap();
        if style.gradient {
            let colors = [style.background, style.bottom];
            let paint = if mode == Mode::Stock {
                horizontal(colors)
            } else {
                gradient(Point::from_xy(55., 0.), Point::from_xy(245., 310.), colors)
            };
            pixels.fill_rect(
                tiny_skia::Rect::from_xywh(0., 0., 320., 320.).unwrap(),
                &paint,
                Transform::identity(),
                None,
            );
        } else {
            pixels.fill(color(style.background));
        }
        Ok(Self {
            pixels,
            font,
            style,
        })
    }
    fn stroke(&mut self, p: &Path, width: f32, rgb: u32, tr: Transform) {
        let pen = Stroke {
            width,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        self.pixels.stroke_path(p, &brush(rgb), &pen, tr, None);
    }
    fn line(&mut self, a: (f32, f32), b: (f32, f32), width: f32, rgb: u32) {
        let mut p = PathBuilder::new();
        p.move_to(a.0, a.1);
        p.line_to(b.0, b.1);
        self.stroke(&p.finish().unwrap(), width, rgb, Transform::identity());
    }
    fn disc(&mut self, x: f32, y: f32, r: f32, rgb: u32) {
        let p = PathBuilder::from_circle(x, y, r).unwrap();
        self.pixels.fill_path(
            &p,
            &brush(rgb),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    fn arc_path(start: f32, length: f32, radius: f32) -> Path {
        let parts = (length * 150.).ceil() as u32;
        let mut path = PathBuilder::new();
        let (x, y) = polar(start, radius);
        path.move_to(x, y);
        for i in 1..=parts {
            let (x, y) = polar(start + length * i as f32 / parts as f32, radius);
            path.line_to(x, y);
        }
        path.finish().unwrap()
    }
    fn arc(&mut self, start: f32, length: f32, rgb: u32, end: Option<u32>) {
        if length <= 0. {
            return;
        }
        let path = Self::arc_path(start, length, 145.);
        let mut paint = brush(rgb);
        if let Some(end) = end {
            let bounds = path.bounds();
            let from = Point::from_xy(bounds.left(), bounds.top());
            let to = Point::from_xy(bounds.right(), bounds.bottom());
            if let Some(shader) = LinearGradient::new(
                from,
                to,
                vec![
                    GradientStop::new(0., color(rgb)),
                    GradientStop::new(1., color(end)),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                paint.shader = shader;
            }
        }
        self.stroke_ring(&path, &paint, 9.);
    }
    fn stroke_ring(&mut self, path: &Path, paint: &Paint, width: f32) {
        let pen = Stroke {
            width,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        self.pixels
            .stroke_path(path, paint, &pen, Transform::identity(), None);
    }
    fn glyphs(&self, text: &str) -> Glyphs {
        let mut g = Glyphs {
            paths: PathBuilder::new(),
            x: 0.,
        };
        for ch in text.chars() {
            if let Some(id) = self.font.glyph_index(ch) {
                self.font.outline_glyph(id, &mut g);
                g.x += self.font.glyph_hor_advance(id).unwrap_or(0) as f32;
            }
        }
        g
    }
    /// Fit the visible ink, not the font's em box.
    fn label(&mut self, text: &str, x: f32, y: f32, height: f32, max_width: f32, rgb: u32) {
        let Some(path) = self.glyphs(text).paths.finish() else {
            return;
        };
        let b = path.bounds();
        let s = (height / b.height()).min(max_width / b.width());
        let tr = Transform::from_row(
            s,
            0.,
            0.,
            -s,
            x - (b.left() + b.right()) * s * 0.5,
            y + (b.top() + b.bottom()) * s * 0.5,
        );
        if let Some(outline) = self.style.outline {
            self.stroke(&path, 2.4 / s, outline, tr);
        }
        self.pixels
            .fill_path(&path, &brush(rgb), FillRule::Winding, tr, None);
    }
    fn logo(&mut self, y: f32) {
        if self.style.logo {
            self.label("NZXT", 160., y, 13., 65., self.style.text);
        }
    }
    fn info(&mut self, page: &Page, readings: &Readings) {
        let n = page.layout.count();
        let dy = if self.style.logo { -9. } else { 0. };
        for (i, &m) in page.metrics().iter().enumerate() {
            let val = readings.value(m);
            let (name, unit, max) = metric_info(m);
            let accent = self.style.colors[i];
            if self.style.rings {
                let part = 1. / n as f32;
                let start = if n == 1 {
                    0.592
                } else {
                    0.5 + part * i as f32 + 0.014
                };
                let length = if n == 1 { 0.816 } else { part - 0.028 };
                self.arc(
                    start,
                    length,
                    blend(self.style.background, accent, 0.16),
                    None,
                );
                if let Some(v) = val {
                    let ratio = (v / max).clamp(0., 1.);
                    self.arc(start, length * ratio, accent, self.style.ring_end[i]);
                    let (x, y) = polar(start + length * ratio, 145.);
                    self.disc(x, y, 3., 0xffffff);
                }
            }
            let fahrenheit = page.fahrenheit && unit == "°C";
            let unit = if fahrenheit { "°F" } else { unit };
            let value = match val {
                Some(v) if fahrenheit => format!("{:.0}", v * 1.8 + 32.),
                Some(v) if n == 1 && m == Metric::Liquid => format!("{v:.1}"),
                Some(v) => format!("{v:.0}"),
                None => "—".into(),
            };
            match page.layout {
                Layout::Single => {
                    self.label(name, 160., 90. + dy, 17., 138., accent);
                    self.label(&value, 160., 163. + dy, 77., 220., self.style.text);
                    self.label(unit, 160., 228. + dy, 19., 88., accent);
                }
                Layout::Columns => {
                    let x = [95., 225.][i];
                    self.label(name, x, 111. + dy, 14., 96., accent);
                    self.label(&value, x, 165. + dy, 46., 110., self.style.text);
                    self.label(unit, x, 213. + dy, 14., 76., accent);
                    if i == 0 {
                        self.line(
                            (160., 98. + dy),
                            (160., 227. + dy),
                            1.,
                            blend(self.style.text, self.style.background, 0.75),
                        );
                    }
                }
                Layout::Rows | Layout::Triple => {
                    let three = n == 3;
                    let y = 160.
                        + dy
                        + (i as f32 - (n - 1) as f32 * 0.5) * if three { 66. } else { 94. };
                    self.label(name, 97., y, if three { 13. } else { 15. }, 62., accent);
                    self.label(
                        &value,
                        180.,
                        y,
                        if three { 31. } else { 42. },
                        87.,
                        self.style.text,
                    );
                    self.label(unit, 244., y, 13., 40., accent);
                }
            }
        }
        self.logo(if n == 1 { 276. } else { 259. });
    }
    fn radial_fill(&mut self, colors: [u32; 2], ratio: Option<f32>) {
        // Leave a small black gap on both sides of the moving marker.
        const START: f32 = 0.625;
        const END: f32 = 1.375;
        const GAP: f32 = 18. / 360.;
        let paint = horizontal(colors);
        let mut segment = |a: f32, b: f32| {
            if b > a {
                self.stroke_ring(&Self::arc_path(a, b - a, 144.), &paint, 32.);
            }
        };
        if let Some(ratio) = ratio {
            let at = START + ratio * (END - START);
            segment(START, at - GAP);
            segment(at + GAP, END);
            let (x, y) = polar(at, 144.);
            self.disc(x, y, 16., blend(colors[0], colors[1], x / SIZE as f32));
        } else {
            segment(START, END);
        }
    }
    fn stock_reading(&mut self, face: StockFace, x: f32, number: &str, suffix: &str) {
        // KrakenDisplay figures use a 600 x 760 grid. Center the cells, not the ink:
        // a narrow 1 must not move its neighbor or the degree sign between samples.
        const CAP: f32 = 760.;
        let (y, height, half_width, raise) = match face {
            StockFace::Dual => (146., 38., 50., 2.),
            StockFace::Liquid => (165., 90., 120., 9.),
            StockFace::Radial | StockFace::Full => (153., 76., 116., 1.),
        };
        let (unit_w, unit_h) = match suffix {
            "°" => (16., 16.),
            "°F" => (27., 20.),
            "%" => (21., 20.),
            _ => (0., 0.),
        };
        let unit_scale = height / 76.;
        let reserved = if suffix.is_empty() {
            0.
        } else {
            (unit_w + 3.) * unit_scale
        };
        let digits = self.glyphs(number);
        let half = digits.x * 0.5;
        let scale = f32::min(height / CAP, (half_width - reserved) / half);
        let tr = Transform::from_row(
            scale,
            0.,
            0.,
            -scale,
            x - half * scale,
            y + CAP * scale * 0.5,
        );
        self.pixels.fill_path(
            &digits.paths.finish().unwrap(),
            &brush(0xffffff),
            FillRule::Winding,
            tr,
            None,
        );
        if !suffix.is_empty() {
            self.label(
                suffix,
                x + half * scale + (3. + unit_w * 0.5) * unit_scale,
                y - CAP * scale * 0.5 - raise + unit_h * unit_scale * 0.5,
                unit_h * unit_scale,
                unit_w * unit_scale,
                0xffffff,
            );
        }
    }
    fn stock(&mut self, page: &Page, readings: &Readings) {
        const WHITE: u32 = 0xffffff;
        // Dedicated NZXT wordmark outline, not four letters in the UI font.
        const WORDMARK: &str = "\u{e000}";
        let stock = &page.stock;
        let dual = stock.face == StockFace::Dual;
        if stock.face == StockFace::Liquid {
            let ring = PathBuilder::from_circle(160., 160., 149.5).unwrap();
            self.stroke_ring(&ring, &brush(WHITE), 21.);
        }
        self.label(
            WORDMARK,
            160.,
            if dual { 89. } else { 78.5 },
            18.4,
            72.,
            WHITE,
        );
        for (i, &m) in page.metrics().iter().enumerate() {
            let (name, unit, max) = metric_info(m);
            let raw = readings.value(m);
            // CAM maps all temperature indicators to 0–100 °C, including coolant.
            let limit = if unit == "°C" { 100. } else { max };
            let ratio = raw.map(|v| (v / limit).clamp(0., 1.));
            if stock.face == StockFace::Radial {
                self.radial_fill(stock.colors, ratio);
            } else if dual
                && let Some(r) = ratio
                && r > 0.
            {
                // Two 144° sweeps centered on 9 and 3 o'clock, with black between them.
                let length = r * 0.4;
                let midpoint = [0.75, 0.25][i];
                let path = Self::arc_path(midpoint - length / 2., length, 144.);
                self.stroke_ring(&path, &brush(stock.colors[i]), 32.);
            }

            let x = if dual { [106., 214.][i] } else { 160. };
            if let Some(value) = raw {
                let (value, suffix) = match unit {
                    "°C" if stock.fahrenheit => (value * 1.8 + 32., "°F"),
                    "°C" => (value, "°"),
                    "%" => (value, "%"),
                    _ => (value, ""),
                };
                self.stock_reading(stock.face, x, &format!("{value:.0}"), suffix);
            } else {
                self.stock_reading(stock.face, x, "—", "");
            }
            let caption = match m {
                Metric::Liquid => "Liquid",
                Metric::CpuClock => "CPU MHz",
                Metric::GpuClock => "GPU MHz",
                Metric::Pump => "PUMP RPM",
                Metric::Fan => "FAN RPM",
                _ => name,
            };
            match stock.face {
                StockFace::Liquid => self.label(caption, x, 242., 21., 96., WHITE),
                StockFace::Dual => {
                    let (y, h) = if m == Metric::Liquid {
                        (202., 28.)
                    } else {
                        (200., 23.)
                    };
                    self.label(caption, x, y, h, 96., stock.colors[i]);
                }
                StockFace::Radial | StockFace::Full => {
                    let (y, h) = if m == Metric::Liquid {
                        (237., 29.)
                    } else {
                        (234., 22.)
                    };
                    self.label(caption, x, y, h, 164., WHITE);
                }
            }
        }
    }
    fn clock(&mut self, page: &Page, now: SYSTEMTIME) {
        let accent = self.style.colors[0];
        let text = self.style.text;
        let sec = now.wSecond as f32 / 60.;
        let min = (now.wMinute as f32 + sec) / 60.;
        let h = (now.wHour as f32 + min) / 12.;
        if self.style.rings {
            for i in 0..60 {
                let tick = i as f32 / 60.;
                let big = i % 5 == 0;
                self.line(
                    polar(tick, if big { 133. } else { 141. }),
                    polar(tick, 146.),
                    if big { 3.5 } else { 1.6 },
                    if big {
                        accent
                    } else {
                        blend(self.style.background, text, 0.4)
                    },
                );
            }
        }
        let date = format!("{:02} / {:02} / {:04}", now.wDay, now.wMonth, now.wYear);
        if page.analog {
            self.logo(97.);
            if page.show_date {
                self.label(&date, 160., 216., 13., 126., text);
            }
            self.line((160., 160.), polar(h, 70.), 10., text);
            self.line((160., 160.), polar(min, 111.), 6., text);
            if page.show_seconds {
                self.line(
                    polar(sec + 0.5, 22.),
                    polar(sec, 125.),
                    2.,
                    self.style.colors[1],
                );
            }
            self.disc(160., 160., 7., accent);
        } else {
            let hour = if page.hour12 {
                hour12(now.wHour)
            } else {
                now.wHour
            };
            let time = format!("{hour:02}:{:02}", now.wMinute);
            self.logo(81.);
            let y = if page.show_date || page.show_seconds || page.hour12 {
                146.
            } else {
                160.
            };
            self.label(&time, 160., y, 60., 231., text);
            let ampm = if !page.hour12 {
                ""
            } else if now.wHour < 12 {
                "AM"
            } else {
                "PM"
            };
            let sub = if page.show_seconds {
                format!("{:02} {ampm}", now.wSecond)
            } else {
                ampm.into()
            };
            self.label(&sub, 160., 207., 18., 140., accent);
            if page.show_date {
                self.label(
                    &date,
                    160.,
                    if sub.is_empty() { 213. } else { 241. },
                    13.,
                    152.,
                    text,
                );
            }
        }
    }
    fn effect(&mut self, page: &Page, ms: u64) {
        let turn = (ms as f32 * page.speed as f32 / 12000.).fract();
        if page.spectrum {
            let stops = (0..=12)
                .map(|i| GradientStop::new(i as f32 / 12., color(hue(i as f32 / 12. + turn))))
                .collect();
            let mut p = Paint::default();
            p.shader = LinearGradient::new(
                Point::from_xy(0., 80.),
                Point::from_xy(320., 240.),
                stops,
                SpreadMode::Pad,
                Transform::identity(),
            )
            .unwrap();
            self.pixels.fill_rect(
                tiny_skia::Rect::from_xywh(0., 0., 320., 320.).unwrap(),
                &p,
                Transform::identity(),
                None,
            );
        } else {
            let [a, b, _] = self.style.colors;
            self.disc(160., 160., 160., a);
            let mut half = PathBuilder::new();
            half.move_to(160., 0.);
            half.cubic_to(373.333, 0., 373.333, 320., 160., 320.);
            half.close();
            self.pixels.fill_path(
                &half.finish().unwrap(),
                &brush(b),
                FillRule::Winding,
                Transform::from_rotate_at(turn * 360., 160., 160.),
                None,
            );
            for (t, outer, inner) in [(turn, a, b), (turn + 0.5, b, a)] {
                let (x, y) = polar(t, 80.);
                self.disc(x, y, 80., outer);
                self.disc(x, y, 18., inner);
            }
        }
        self.logo(160.);
    }
}
fn hour12(hour: u16) -> u16 {
    (hour + 11) % 12 + 1
}
fn blend(a: u32, b: u32, f: f32) -> u32 {
    let ch =
        |n: u32| (((a >> n) & 255) as f32 * (1. - f) + ((b >> n) & 255) as f32 * f).round() as u32;
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}
fn hue(t: f32) -> u32 {
    let palette = [
        0xff4057, 0xffbb45, 0x44ef75, 0x30dafa, 0x6561fa, 0xee55e4, 0xff4057,
    ];
    let t = t.fract() * 6.;
    let i = t as usize;
    blend(palette[i], palette[i + 1], t.fract())
}

pub fn draw(page: &Page, readings: &Readings, ms: u64) -> Result<(Vec<u8>, u64), String> {
    // Stock faces have their own palette and never inherit custom outlines or backgrounds.
    let stock_style;
    let style = if page.mode == Mode::Stock {
        let full = page.stock.face == StockFace::Full;
        stock_style = Style {
            background: if full { page.stock.colors[0] } else { 0 },
            bottom: page.stock.colors[1],
            gradient: full,
            ..Style::default()
        };
        &stock_style
    } else {
        &page.style
    };
    let mut canvas = Canvas::new(style, page.mode)?;
    let delay = match page.mode {
        Mode::Info => {
            canvas.info(page, readings);
            1000
        }
        Mode::Stock => {
            canvas.stock(page, readings);
            1000
        }
        Mode::Clock => {
            let mut now = SYSTEMTIME::default();
            // SAFETY: GetLocalTime initializes the entire output struct synchronously.
            unsafe { GetLocalTime(&mut now) };
            canvas.clock(page, now);
            (if page.show_seconds {
                1000
            } else {
                60000 - u64::from(now.wSecond) * 1000
            }) - u64::from(now.wMilliseconds)
        }
        Mode::Effects => {
            canvas.effect(page, ms);
            80
        }
        _ => unreachable!(),
    };
    Ok((canvas.pixels.take(), delay))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn midnight_and_noon_are_twelve() {
        assert_eq!([0, 1, 12, 13, 23].map(hour12), [12, 1, 12, 1, 11]);
    }
    #[test]
    fn stock_faces_use_real_readings_and_do_not_inherit_custom_colors() {
        let mut page = Page {
            mode: Mode::Stock,
            ..Page::default()
        };
        page.style.outline = Some(0xff0000);
        let mut readings = Readings::default();
        let pixel = |img: &[u8], x: usize, y: usize| {
            let i = (SIZE as usize * y + x) * 4;
            [img[i], img[i + 1], img[i + 2]]
        };
        let (missing, _) = draw(&page, &readings, 0).unwrap();
        assert!(readings.missing(&page).is_some());
        readings.pc.cpu_temp = Some(0.);
        let (zero, _) = draw(&page, &readings, 0).unwrap();
        assert_ne!(missing, zero);
        assert_eq!(readings.missing(&page), None);
        assert_eq!(pixel(&zero, 160, 265), [0; 3]);

        page.stock.face = StockFace::Full;
        let (full, _) = draw(&page, &readings, 0).unwrap();
        assert!(pixel(&full, 40, 160)[0] < pixel(&full, 280, 160)[0]);
        page.stock.face = StockFace::Dual;
        readings.pc.gpu_temp = Some(55.);
        let (dual, _) = draw(&page, &readings, 0).unwrap();
        assert_eq!(pixel(&dual, 16, 160), [0; 3]);
        assert!(pixel(&dual, 304, 160)[0] > 100);
        assert_eq!(pixel(&dual, 160, 16), [0; 3]);

        page.stock.face = StockFace::Liquid;
        assert!(readings.missing(&page).is_some());
        readings.cooler = Some(Status {
            liquid: 28.,
            ..Default::default()
        });
        assert_eq!(readings.missing(&page), None);
        let (liquid, _) = draw(&page, &readings, 0).unwrap();
        assert_eq!(pixel(&liquid, 160, 309), [255; 3]);
        page.stock.fahrenheit = true;
        assert_ne!(liquid, draw(&page, &readings, 0).unwrap().0);
    }
    #[test]
    fn stock_coolant_marker_tracks_celsius_even_when_showing_fahrenheit() {
        let mut page = Page {
            mode: Mode::Stock,
            ..Page::default()
        };
        page.stock.metrics[0] = Metric::Liquid;
        let readings = Readings {
            cooler: Some(Status {
                liquid: 28.,
                ..Default::default()
            }),
            ..Default::default()
        };
        let (celsius, _) = draw(&page, &readings, 0).unwrap();
        page.stock.fahrenheit = true;
        let (fahrenheit, _) = draw(&page, &readings, 0).unwrap();
        // At 28 °C the marker is near 10 o'clock, with black gaps on both sides.
        for image in [&celsius, &fahrenheit] {
            for (degrees, lit) in [(-68.5_f32, false), (-59.4, true), (-50.5, false)] {
                let (x, y) = polar(degrees / 360., 144.);
                let p = (y as usize * SIZE as usize + x as usize) * 4;
                assert_eq!(image[p + 2] != 0, lit);
            }
        }
        assert_ne!(celsius, fahrenheit);
    }
    #[test]
    fn stock_dual_does_not_merge_wide_readings_or_labels() {
        let mut page = Page {
            mode: Mode::Stock,
            ..Page::default()
        };
        page.stock.face = StockFace::Dual;
        page.stock.fahrenheit = true;
        let mut readings = Readings::default();
        readings.pc.cpu_temp = Some(100.);
        readings.pc.gpu_load = Some(100.);
        readings.pc.cpu_mhz = Some(5240.);
        readings.cooler = Some(Status {
            pump: 2700,
            ..Default::default()
        });
        for metrics in [
            [Metric::CpuTemp, Metric::GpuLoad],
            [Metric::CpuClock, Metric::Pump],
        ] {
            page.stock.metrics = metrics;
            let (frame, _) = draw(&page, &readings, 0).unwrap();
            let lit = |x: usize, y: usize| {
                let p = (y * SIZE as usize + x) * 4;
                frame[p..p + 3] != [0; 3]
            };
            for y in 110..220 {
                assert!((156..164).all(|x| !lit(x, y)));
            }
            for x in [57, 165] {
                for y in [130, 190] {
                    assert!((y..y + 20).any(|j| (x..x + 98).any(|i| lit(i, j))));
                }
            }
        }
    }
    #[test]
    fn missing_sensor_is_not_a_real_zero() {
        let page = Page::default();
        let mut readings = Readings::default();
        let (missing, _) = draw(&page, &readings, 0).unwrap();
        readings.cooler = Some(Status::default());
        let (zero, _) = draw(&page, &readings, 0).unwrap();
        assert_ne!(zero, missing);
        assert_eq!(readings.missing(&page), None);
    }
}
