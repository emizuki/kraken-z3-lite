//! Preview requests never configure or upload to USB. A separate snapshot owns the live rotation.
use crate::{
    device::{Device, Info},
    faces::{self, Readings},
    media,
    project::{Metric, Mode, Page, Project, SIZE},
    stats::Sensors,
};
use rune::{Pixels, Waker};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Once,
    Live,
    Startup,
    LiveStartup { spotify: bool },
    Resume,
}
impl Delivery {
    pub fn is_live(self) -> bool {
        matches!(self, Self::Live | Self::LiveStartup { .. } | Self::Resume)
    }
}

pub enum Command {
    Preview(Project, u64),
    HidePreview,
    Apply {
        project: Project,
        delivery: Delivery,
    },
    Stop,
    Stock,
    Scan,
    Close,
}
pub enum LcdState {
    SentOnce,
    StartupSaved,
    LiveSaved(crate::startup::Session),
    Live,
    Stopped,
    Restored,
}
pub enum Event {
    Connected(Result<Info, String>),
    Preview(u64, usize, Result<Option<&'static str>, String>),
    Lcd(Result<LcdState, String>),
    Media(Result<(PathBuf, Arc<media::Media>), String>),
    Profile(Result<Project, String>),
}
#[derive(Clone)]
pub struct Sink {
    sender: Sender<Event>,
    wake: Waker,
}
impl Sink {
    pub fn send(&self, event: Event) {
        if self.sender.send(event).is_ok() {
            (self.wake)();
        }
    }
}
pub struct Worker {
    pub tx: Sender<Command>,
    pub events: Receiver<Event>,
    pub sink: Sink,
}
impl Worker {
    pub fn start(wake: Waker, pixels: Pixels) -> Self {
        let (tx, rx) = mpsc::channel();
        let (sender, events) = mpsc::channel();
        let sink = Sink { sender, wake };
        let notify = sink.clone();
        thread::spawn(move || Engine::default().run(rx, notify, pixels));
        Self { tx, events, sink }
    }
    pub fn close(self) {
        let _ = self.tx.send(Command::Close);
        // Never hold the window thread in a driver, COM or USB wait at shutdown.
    }
}

struct Playback {
    project: Project,
    start: Instant,
    due: Option<Instant>,
    first: bool,
    delivery: Delivery,
    cover: Option<Arc<media::Media>>,
}
impl Playback {
    fn new(project: Project, delivery: Delivery) -> Self {
        let now = Instant::now();
        Self {
            project,
            start: now,
            due: Some(now),
            first: true,
            delivery,
            cover: None,
        }
    }
    fn current(&self) -> (&Page, usize, u64, u64) {
        let (i, ms, left) = self.project.slide(self.start.elapsed());
        (&self.project.pages[i], i, ms, left)
    }
    fn schedule(&mut self, now: Instant, ms: u64) {
        self.due = (self.delivery.is_live() && ms != u64::MAX)
            .then(|| now + Duration::from_millis(ms.max(1)));
    }
    fn ready(&self) -> bool {
        self.due.is_some_and(|t| t <= Instant::now())
    }
}

#[derive(Default)]
struct Engine {
    device: Option<Device>,
    sources: Option<Sensors>,
    readings: Readings,
    pc_at: Option<Instant>,
    liquid_at: Option<Instant>,
    spotify: Option<crate::music::Spotify>,
}
fn elapsed(at: Option<Instant>, millis: u64) -> bool {
    at.is_none_or(|t| t.elapsed() >= Duration::from_millis(millis))
}

impl Engine {
    fn connect(&mut self) -> Result<Info, String> {
        self.device = None;
        self.liquid_at = None;
        self.readings.cooler = None;
        let mut device = Device::open()?;
        let info = device.info()?;
        self.device = Some(device);
        Ok(info)
    }
    fn device(&mut self) -> Result<&mut Device, String> {
        self.device
            .as_mut()
            .ok_or_else(|| "Kraken Z is not connected.".into())
    }
    fn sample(&mut self, page: &Page) {
        let water = |m: &Metric| matches!(m, Metric::Liquid | Metric::Pump | Metric::Fan);
        if page.metrics().iter().any(water) && elapsed(self.liquid_at, 750) {
            self.readings.cooler = self.device.as_mut().and_then(|d| d.status().ok());
            self.liquid_at = Some(Instant::now());
        }
        if page.metrics().iter().any(|m| !water(m)) && elapsed(self.pc_at, 750) {
            self.readings.pc = self.sources.get_or_insert_with(Sensors::new).sample();
            self.pc_at = Some(Instant::now());
        }
    }
    fn cover(&mut self) -> Result<Option<Arc<media::Media>>, String> {
        if self.spotify.is_none() {
            self.spotify = Some(crate::music::Spotify::open()?);
        }
        self.spotify.as_mut().unwrap().cover()
    }
    fn render(&mut self, page: &Page, ms: u64, angle: u8) -> Result<(Vec<u8>, u64), String> {
        page.ready()?;
        if !page.metrics().is_empty() {
            self.sample(page);
        }
        let (rgba, delay) = match page.mode {
            Mode::Picture => page.media.as_ref().unwrap().render(page.transform, ms),
            Mode::Spotify => (
                self.cover()?
                    .ok_or(crate::music::NONE)?
                    .render(Default::default(), 0)
                    .0,
                2000,
            ),
            _ => faces::draw(page, &self.readings, ms)?,
        };
        Ok((media::rotate(rgba, angle), delay))
    }
    fn stream(&mut self, play: &mut Playback) -> Result<Option<LcdState>, String> {
        let (page, _, ms, left) = play.current();
        let angle = play.project.angle;
        // A GIF is transferred once and decoded by the Kraken, not streamed frame by frame.
        let gif = page.mode == Mode::Picture && page.media.as_ref().is_some_and(|a| a.animated());
        let cover = if page.mode == Mode::Spotify {
            page.ready()?;
            let Some(photo) = self.cover()? else {
                // Spotify need not be playing at sign-in. Keep carousel time advancing without writing USB.
                if play.first && play.delivery != Delivery::Resume {
                    return Err(crate::music::NONE.into());
                }
                play.cover = None;
                play.schedule(Instant::now(), left.min(2000));
                return Ok(None);
            };
            if play
                .cover
                .as_ref()
                .is_some_and(|old| Arc::ptr_eq(old, &photo))
            {
                play.schedule(Instant::now(), left.min(2000));
                return Ok(None);
            }
            Some(photo)
        } else {
            None
        };
        let (bytes, delay) = if gif {
            (
                page.media
                    .as_ref()
                    .unwrap()
                    .encode_gif(page.transform, angle)?,
                u64::MAX,
            )
        } else {
            let (mut rgba, delay) = if let Some(photo) = &cover {
                (
                    media::rotate(photo.render(Default::default(), 0).0, angle),
                    2000,
                )
            } else {
                self.render(page, ms, angle)?
            };
            if let Some(missing) = self.readings.missing(page) {
                // CPU load needs two time samples; HWiNFO may still be starting at login.
                if play.delivery == Delivery::Resume
                    && play.start.elapsed() < Duration::from_secs(30)
                    && page
                        .metrics()
                        .iter()
                        .any(|m| matches!(m, Metric::CpuLoad | Metric::CpuTemp))
                    && !page.metrics().iter().any(|m| {
                        matches!(m, Metric::Liquid | Metric::Pump | Metric::Fan)
                            && self.readings.cooler.is_none()
                    })
                {
                    play.schedule(Instant::now(), left.min(1000));
                    return Ok(None);
                }
                return Err(missing.into());
            }
            for alpha in rgba[3..].iter_mut().step_by(4) {
                *alpha = 0;
            }
            (rgba, delay)
        };
        let device = self.device()?;
        let turns = ((angle + 1) / 3) % 4;
        if play.first {
            device.configure(play.project.brightness, turns)?;
        }
        device.upload(gif, &bytes)?;
        play.cover = cover;
        let now = Instant::now();
        play.schedule(now, delay.max(200).min(left));
        if !play.first {
            return Ok(None);
        }
        play.first = false;
        if play.delivery != Delivery::Resume {
            play.start = now;
        }
        // Save only after the first upload was acknowledged, never on preview or subsequent frames.
        let failed = |e| format!("Sent to LCD, but could not save startup settings: {e}");
        let state = match play.delivery {
            Delivery::Startup => {
                crate::startup::save(gif, play.project.brightness, turns, &bytes)
                    .map_err(failed)?;
                LcdState::StartupSaved
            }
            Delivery::LiveStartup { spotify } => {
                let session = crate::startup::save_live(&play.project, spotify).map_err(failed)?;
                LcdState::LiveSaved(session)
            }
            _ if play.due.is_some() => LcdState::Live,
            _ => LcdState::SentOnce,
        };
        Ok(Some(state))
    }
    fn run(&mut self, rx: Receiver<Command>, sink: Sink, pixels: Pixels) {
        let mut draft = None::<Playback>;
        let mut live = None::<Playback>;
        let mut rev = 0;
        let mut last = None;
        loop {
            let due = [draft.as_ref(), live.as_ref()]
                .into_iter()
                .flatten()
                .filter_map(|p| p.due)
                .min();
            let next = match due {
                Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(c) => Some(c),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(_) => break,
                },
                None => match rx.recv() {
                    Ok(c) => Some(c),
                    Err(_) => break,
                },
            };
            // Coalesce drag positions before rasterizing. Only an explicit Apply replaces the live snapshot.
            for cmd in next.into_iter().chain(rx.try_iter()) {
                match cmd {
                    Command::Preview(project, id) => {
                        draft = Some(Playback::new(project, Delivery::Live));
                        rev = id;
                    }
                    Command::HidePreview => {
                        draft = None;
                        last = None;
                    }
                    Command::Scan => {
                        live = None;
                        sink.send(Event::Connected(self.connect()));
                        if let Some(p) = &mut draft {
                            p.due = Some(Instant::now());
                        }
                    }
                    Command::Apply { project, delivery } => {
                        if self.device.is_some() {
                            live = Some(Playback::new(project, delivery));
                        } else {
                            sink.send(Event::Lcd(Err("No LCD connection.".into())));
                        }
                    }
                    Command::Stop => {
                        live = None;
                        sink.send(Event::Lcd(Ok(LcdState::Stopped)));
                    }
                    Command::Stock => {
                        live = None;
                        let result = self
                            .device()
                            .and_then(Device::liquid_mode)
                            .map(|_| LcdState::Restored);
                        sink.send(Event::Lcd(result));
                    }
                    Command::Close => return,
                }
            }
            if let Some(play) = &mut live
                && play.ready()
            {
                match self.stream(play) {
                    Ok(Some(state)) => {
                        if play.due.is_none() {
                            live = None;
                        }
                        sink.send(Event::Lcd(Ok(state)));
                    }
                    Ok(None) => (),
                    Err(e) => {
                        live = None;
                        sink.send(Event::Lcd(Err(e)));
                    }
                }
            }
            if let Some(play) = &mut draft
                && play.ready()
            {
                let now = Instant::now();
                let (page, i, ms, left) = play.current();
                let result = match self.render(page, ms, play.project.angle) {
                    Ok((rgba, delay)) => {
                        let warning = self.readings.missing(page);
                        pixels.set(SIZE, SIZE, rgba);
                        play.schedule(now, delay.min(left));
                        Ok(warning)
                    }
                    Err(e) => {
                        let wait = if page.mode == Mode::Spotify && page.spotify_on {
                            left.min(2000)
                        } else {
                            left
                        };
                        play.schedule(now, wait);
                        Err(e)
                    }
                };
                let update = (rev, i, result);
                if last.as_ref() != Some(&update) {
                    sink.send(Event::Preview(rev, i, update.2.clone()));
                    last = Some(update);
                }
            }
            if self.spotify.is_some()
                && ![&draft, &live].into_iter().flatten().any(|p| {
                    let page = p.current().0;
                    page.mode == Mode::Spotify && page.spotify_on
                })
            {
                self.spotify = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_shot_never_schedules_a_second_clock_or_effect_frame() {
        for mode in [Mode::Clock, Mode::Effects] {
            let mut project = Project::default();
            project.pages[0].mode = mode;
            let (_, delay) = faces::draw(&project.pages[0], &Readings::default(), 0).unwrap();
            let mut once = Playback::new(project.clone(), Delivery::Once);
            let now = Instant::now();
            once.schedule(now, delay);
            assert!(once.due.is_none());
            for delivery in [
                Delivery::Live,
                Delivery::LiveStartup { spotify: false },
                Delivery::Resume,
            ] {
                let mut live = Playback::new(project.clone(), delivery);
                assert!(live.ready());
                live.schedule(now, delay);
                assert!(live.due.is_some_and(|due| due > now));
            }
        }
    }

    #[test]
    fn sign_in_waits_for_initial_cpu_sample_without_sending_empty_readings() {
        let mut project = Project::default();
        project.pages[0].metrics[0] = Metric::CpuLoad;
        let mut live = Playback::new(project, Delivery::Resume);
        let now = Instant::now();
        let mut engine = Engine {
            pc_at: Some(now),
            ..Default::default()
        };
        assert!(matches!(engine.stream(&mut live), Ok(None)));
        assert!(live.first && live.due.is_some_and(|t| t > now));
        live.start = now - Duration::from_secs(31);
        assert!(matches!(engine.stream(&mut live), Err(e) if e.contains("not reporting data")));
    }

    #[test]
    fn offline_worker_rejects_apply_and_waits_for_spotify_consent() {
        let worker = Worker::start(Arc::new(|| {}), Pixels::new());
        let mut project = Project::default();
        project.pages[0].mode = Mode::Clock;
        let receive = || worker.events.recv_timeout(Duration::from_secs(2)).unwrap();
        for delivery in [
            Delivery::Once,
            Delivery::Live,
            Delivery::Startup,
            Delivery::LiveStartup { spotify: false },
            Delivery::Resume,
        ] {
            worker
                .tx
                .send(Command::Apply {
                    project: project.clone(),
                    delivery,
                })
                .unwrap();
            assert!(matches!(receive(), Event::Lcd(Err(e)) if e == "No LCD connection."));
        }
        project.pages[0].mode = Mode::Spotify;
        worker.tx.send(Command::Preview(project, 1)).unwrap();
        assert!(matches!(receive(), Event::Preview(1, 0, Err(_))));
        worker.close();
    }
}
