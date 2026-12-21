use crate::media::{Media, Transform};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc, time::Duration};

pub const MAX_PAGES: usize = 5;
pub const SIZE: u32 = 320;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Info,
    Stock,
    Picture,
    Clock,
    Spotify,
    Effects,
}
impl Mode {
    pub const ALL: [Self; 6] = [
        Self::Info,
        Self::Stock,
        Self::Picture,
        Self::Clock,
        Self::Spotify,
        Self::Effects,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "Metrics",
            Self::Picture => "Image / GIF",
            Self::Clock => "Clock",
            Self::Stock => "CAM Stock",
            Self::Spotify => "Spotify",
            Self::Effects => "Effects",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Metric {
    Liquid,
    CpuTemp,
    GpuTemp,
    CpuLoad,
    GpuLoad,
    CpuClock,
    GpuClock,
    Ram,
    Pump,
    Fan,
}
impl Metric {
    pub const ALL: [Self; 10] = [
        Self::Liquid,
        Self::CpuTemp,
        Self::GpuTemp,
        Self::CpuLoad,
        Self::GpuLoad,
        Self::CpuClock,
        Self::GpuClock,
        Self::Ram,
        Self::Pump,
        Self::Fan,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Liquid => "Liquid temperature",
            Self::CpuTemp => "CPU temperature",
            Self::GpuTemp => "GPU temperature",
            Self::CpuLoad => "CPU load",
            Self::GpuLoad => "GPU load",
            Self::CpuClock => "CPU clock",
            Self::GpuClock => "GPU clock",
            Self::Ram => "RAM usage",
            Self::Pump => "Pump RPM",
            Self::Fan => "Fan RPM",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    Single,
    Columns,
    Rows,
    Triple,
}
impl Layout {
    pub fn count(self) -> usize {
        match self {
            Self::Single => 1,
            Self::Columns | Self::Rows => 2,
            Self::Triple => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StockFace {
    Radial,
    Full,
    Dual,
    Liquid,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Stock {
    pub face: StockFace,
    pub metrics: [Metric; 2],
    pub colors: [u32; 2],
    pub fahrenheit: bool,
}
impl Default for Stock {
    fn default() -> Self {
        Self {
            face: StockFace::Radial,
            metrics: [Metric::CpuTemp, Metric::GpuTemp],
            colors: [0x6b00de, 0xd600bf],
            fahrenheit: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Style {
    pub colors: [u32; 3],
    #[serde(default)]
    pub ring_end: [Option<u32>; 3],
    pub text: u32,
    pub background: u32,
    pub bottom: u32,
    pub gradient: bool,
    pub outline: Option<u32>,
    pub logo: bool,
    pub rings: bool,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            colors: [0x62eac7, 0xb8a2ff, 0xffaf76],
            ring_end: [None; 3],
            text: 0xeff6ff,
            background: 0x112731,
            bottom: 0x050a12,
            gradient: true,
            outline: None,
            logo: true,
            rings: true,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Page {
    pub mode: Mode,
    pub seconds: u8,
    pub layout: Layout,
    pub metrics: [Metric; 3],
    pub fahrenheit: bool,
    pub style: Style,
    #[serde(default)]
    pub stock: Stock,
    pub analog: bool,
    pub hour12: bool,
    pub show_date: bool,
    pub show_seconds: bool,
    pub spectrum: bool,
    pub speed: u8,
    pub source: Option<PathBuf>,
    #[serde(skip)]
    pub media: Option<Arc<Media>>,
    pub transform: Transform,
    #[serde(skip)]
    pub spotify_on: bool,
}
impl Default for Page {
    fn default() -> Self {
        Self {
            mode: Mode::Info,
            seconds: 10,
            layout: Layout::Single,
            metrics: [Metric::Liquid, Metric::GpuTemp, Metric::CpuLoad],
            fahrenheit: false,
            style: Style::default(),
            stock: Stock::default(),
            analog: false,
            hour12: false,
            show_date: true,
            show_seconds: true,
            spectrum: false,
            speed: 2,
            source: None,
            media: None,
            transform: Transform::default(),
            spotify_on: false,
        }
    }
}
impl Page {
    pub fn ready(&self) -> Result<(), &'static str> {
        match self.mode {
            Mode::Picture if self.media.is_none() => Err("Choose an image or GIF first."),
            Mode::Spotify if !self.spotify_on => Err("Enable Spotify to preview album art."),
            _ => Ok(()),
        }
    }
    pub fn metrics(&self) -> &[Metric] {
        match self.mode {
            Mode::Info => &self.metrics[..self.layout.count()],
            Mode::Stock => match self.stock.face {
                StockFace::Liquid => &[Metric::Liquid],
                StockFace::Dual => &self.stock.metrics,
                StockFace::Radial | StockFace::Full => &self.stock.metrics[..1],
            },
            _ => &[],
        }
    }
    pub fn move_image(&mut self, start: [f32; 2], dx: f32, dy: f32, angle: u8) {
        let (sn, cs) = (angle as f32 * std::f32::consts::FRAC_PI_6).sin_cos();
        let clamp = |v: f32| v.clamp(-640., 640.);
        self.transform.x = clamp(start[0] + dx * cs + dy * sn);
        self.transform.y = clamp(start[1] + dy * cs - dx * sn);
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Project {
    pub pages: Vec<Page>,
    /// Clockwise 30-degree steps. Firmware stores only quarter turns; custom images bake in the exact angle.
    pub angle: u8,
    pub brightness: u8,
}
impl Default for Project {
    fn default() -> Self {
        Self {
            pages: vec![Page::default()],
            angle: 0,
            brightness: 80,
        }
    }
}
impl Project {
    pub fn needs_updates(&self) -> bool {
        self.pages.len() > 1 || self.pages[0].mode != Mode::Picture
    }
    pub fn uses_spotify(&self) -> bool {
        self.pages.iter().any(|p| p.mode == Mode::Spotify)
    }
    pub fn parse(data: &[u8]) -> Result<Self, String> {
        let p: Self = serde_json::from_slice(data).map_err(|_| "Invalid Kraken Lite profile.")?;
        if !(1..=MAX_PAGES).contains(&p.pages.len())
            || p.angle >= 12
            || p.brightness > 100
            || p.pages.iter().any(|s| {
                !(1..=120).contains(&s.seconds)
                    || !(1..=5).contains(&s.speed)
                    || !(0.25..=4.).contains(&s.transform.zoom)
                    || s.transform.x.abs() > 640.
                    || s.transform.y.abs() > 640.
            })
        {
            return Err("The profile contains out-of-range settings.".into());
        }
        Ok(p)
    }
    pub fn ready(&self) -> Result<(), String> {
        for (i, page) in self.pages.iter().enumerate() {
            page.ready().map_err(|e| format!("Slide {}: {e}", i + 1))?;
        }
        Ok(())
    }
    pub fn slide(&self, elapsed: Duration) -> (usize, u64, u64) {
        let mut ms = elapsed.as_millis() as u64;
        if self.pages.len() == 1 {
            return (0, ms, u64::MAX);
        }
        ms %= self
            .pages
            .iter()
            .map(|s| u64::from(s.seconds) * 1000)
            .sum::<u64>();
        for (i, page) in self.pages.iter().enumerate() {
            let duration = u64::from(page.seconds) * 1000;
            if ms < duration {
                return (i, ms, duration - ms);
            }
            ms -= duration;
        }
        unreachable!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn carousel_keeps_boundaries_after_long_suspension() {
        let mut p = Project::default();
        p.pages.push(Page {
            seconds: 4,
            ..Page::default()
        });
        assert_eq!(p.slide(Duration::from_millis(9999)), (0, 9999, 1));
        assert_eq!(p.slide(Duration::from_secs(10)), (1, 0, 4000));
        assert_eq!(p.slide(Duration::from_secs(140001)), (0, 1000, 9000));
    }
    #[test]
    fn profiles_cannot_enable_spotify_access() {
        let mut p = Project::default();
        p.pages[0].mode = Mode::Spotify;
        p.pages[0].spotify_on = true;
        let loaded = Project::parse(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(loaded.pages[0].mode, Mode::Spotify);
        assert!(!loaded.pages[0].spotify_on && loaded.ready().is_err());
        p.pages[0].seconds = 0;
        assert!(Project::parse(&serde_json::to_vec(&p).unwrap()).is_err());
    }
    #[test]
    fn stock_and_custom_readouts_survive_switching_and_profile_load() {
        let mut p = Project::default();
        let page = &mut p.pages[0];
        page.layout = Layout::Rows;
        page.metrics[1] = Metric::Pump;
        page.mode = Mode::Stock;
        page.stock.face = StockFace::Dual;
        page.stock.metrics = [Metric::Ram, Metric::CpuLoad];
        let mut loaded = Project::parse(&serde_json::to_vec(&p).unwrap()).unwrap();
        let page = &mut loaded.pages[0];
        assert_eq!(page.metrics(), &[Metric::Ram, Metric::CpuLoad]);
        page.stock.face = StockFace::Liquid;
        assert_eq!(page.metrics(), &[Metric::Liquid]);
        page.stock.face = StockFace::Full;
        assert_eq!(page.metrics(), &[Metric::Ram]);
        page.mode = Mode::Info;
        assert_eq!(page.metrics(), &[Metric::Liquid, Metric::Pump]);

        let mut legacy = serde_json::to_value(loaded).unwrap();
        legacy["pages"][0].as_object_mut().unwrap().remove("stock");
        let old = Project::parse(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert_eq!(old.pages[0].metrics(), &[Metric::Liquid, Metric::Pump]);
    }
    #[test]
    fn drag_follows_pointer_on_turned_screen() {
        let mut page = Page::default();
        page.move_image([4., 2.], 30., 10., 3);
        assert!((page.transform.x - 14.).abs() < 0.001 && (page.transform.y + 28.).abs() < 0.001);
    }
}
