#![cfg_attr(not(test), windows_subsystem = "windows")]

mod device;
mod engine;
mod faces;
mod files;
mod media;
mod music;
mod project;
mod startup;
mod stats;
mod tray;
mod ui;

use engine::{Command, Delivery, Event, LcdState, Worker};
use files::Dialog;
use project::{MAX_PAGES, Mode, Page, Project, SIZE};
use rune::{App, AppSpec, ColorScheme, CpuFirst, Pixels, TextEdit, Tx, WindowOptions};
use std::{path::PathBuf, sync::Arc, thread};

const LCD_ENABLED: bool = cfg!(feature = "experimental-lcd");

#[derive(Clone, Copy, Default, PartialEq)]
enum Panel {
    #[default]
    Editor,
    Metric(usize),
    Library(usize),
    Slides,
    Apply(Delivery),
    Stock,
    Startup,
}

struct Editor {
    project: Project,
    index: usize,
    playing: bool,
    shown: usize,
    panel: Panel,
    startup: startup::Status,
    session: Option<startup::Session>,
    handle: rune::AppHandle<Self>,
    tray: Option<rune::Tray>,
    hidden: bool,
    image_url: TextEdit,
    recent: Vec<PathBuf>,
    pixels: Pixels,
    revision: u64,
    mount: Option<u8>,
    compensate: bool,
    preview: Option<Result<Option<&'static str>, String>>,
    connected: bool,
    live: bool,
    busy: bool,
    note: Result<String, String>,
    worker: Option<Worker>,
}
impl Editor {
    fn new(handle: rune::AppHandle<Self>) -> Self {
        let mut project = Project::default();
        project.pages[0].mode = Mode::Clock;
        Self {
            project,
            index: 0,
            playing: false,
            shown: 0,
            panel: Panel::Editor,
            startup: startup::status(),
            session: None,
            handle,
            tray: None,
            hidden: false,
            image_url: TextEdit::default(),
            recent: files::recent(),
            pixels: Pixels::new(),
            revision: 0,
            mount: None,
            compensate: true,
            preview: None,
            connected: false,
            live: false,
            busy: false,
            note: Ok(String::new()),
            worker: None,
        }
    }
    fn setup(&mut self, wake: rune::Waker) {
        self.worker = Some(Worker::start(wake, self.pixels.clone()));
        if self.session.is_some() {
            self.busy = true;
            self.send(Command::Scan);
        } else {
            self.preview();
        }
    }
    fn enable_tray(&mut self) -> Result<(), String> {
        if self.tray.is_none() {
            self.tray = Some(tray::create(self.handle.clone())?);
        }
        Ok(())
    }
    fn hide_to_tray(&mut self) {
        if let Err(e) = self.enable_tray() {
            self.note = Err(e);
            return;
        }
        self.hidden = true;
        self.panel = Panel::Editor;
        self.playing = false;
        self.send(Command::HidePreview);
        self.handle.hide();
    }
    fn open_editor(&mut self) {
        self.handle.open();
        if self.hidden {
            self.hidden = false;
            self.preview();
        }
    }
    fn stop_updates(&mut self) {
        if self.live || self.tray.is_some() {
            self.busy = true;
            self.live = false;
            self.tray = None;
            self.finish_session(None);
            self.send(Command::Stop);
        }
    }
    fn finish_session(&mut self, error: Option<&str>) {
        if let Some(session) = self.session.take() {
            if let Err(e) = session.finish(error) {
                self.note = Err(e);
            }
            self.startup = startup::status();
        }
    }
    fn shutdown(&mut self) {
        if let Some(w) = self.worker.take() {
            w.close();
        }
        self.finish_session(None);
        self.tray = None;
    }
    fn send(&mut self, cmd: Command) {
        if self.worker.as_ref().unwrap().tx.send(cmd).is_err() {
            self.busy = false;
            self.connected = false;
            self.live = false;
            self.note = Err("The display worker stopped. Restart Kraken Lite.".into());
        }
    }
    fn job(&mut self, msg: &str, task: impl FnOnce() -> Event + Send + 'static) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.note = Ok(msg.to_string());
        let sink = self.worker.as_ref().unwrap().sink.clone();
        thread::spawn(move || sink.send(task()));
    }
    fn page(&self) -> &Page {
        &self.project.pages[self.index]
    }
    fn current(&mut self) -> &mut Page {
        &mut self.project.pages[self.index]
    }
    fn preview_angle(&self) -> u8 {
        let offset = if self.compensate {
            self.mount.unwrap_or(0)
        } else {
            0
        };
        (self.project.angle + 12 - offset) % 12
    }
    fn preview(&mut self) {
        self.preview = None;
        self.refresh();
    }
    fn plan(&self, carousel: bool) -> Project {
        if carousel {
            self.project.clone()
        } else {
            Project {
                pages: vec![self.page().clone()],
                angle: self.project.angle,
                brightness: self.project.brightness,
            }
        }
    }
    fn refresh(&mut self) {
        if self.hidden {
            return;
        }
        self.revision += 1;
        let mut plan = self.plan(self.playing);
        // Mount compensation is only a viewing aid. The live plan always uses the absolute angle.
        plan.angle = self.preview_angle();
        self.send(Command::Preview(plan, self.revision));
    }
    fn changed(&mut self) {
        self.panel = Panel::Editor;
        self.playing = false;
        if !self.busy {
            self.note = Ok(String::new());
        }
        self.preview();
    }
    fn edit(&mut self, f: impl FnOnce(&mut Page)) {
        f(self.current());
        self.changed();
    }
    fn choose_mode(&mut self, mode: Mode) {
        if self.page().mode == mode {
            return;
        }
        self.edit(|page| {
            page.spotify_on = false;
            page.mode = mode;
        });
    }
    fn select(&mut self, i: usize) {
        self.index = i;
        self.image_url = TextEdit::default();
        self.changed();
    }
    fn add(&mut self) {
        if self.project.pages.len() >= MAX_PAGES {
            return;
        }
        self.project.pages.push(Page {
            mode: Mode::Clock,
            style: self.page().style.clone(),
            ..Page::default()
        });
        self.select(self.project.pages.len() - 1);
    }
    fn remove(&mut self) {
        if self.project.pages.len() > 1 {
            self.project.pages.remove(self.index);
            self.select(self.index.min(self.project.pages.len() - 1));
        }
    }
    fn rotate(&mut self, delta: u8) {
        self.project.angle = (self.project.angle + delta) % 12;
        self.changed();
    }
    fn file(&mut self, path: PathBuf) {
        self.job("Opening image…", move || {
            Event::Media(media::Media::load(&path).map(|m| (path, Arc::new(m))))
        });
    }
    fn dialog(&mut self, d: Dialog) {
        let Some(path) = files::pick(d) else {
            return;
        };
        match d {
            Dialog::Image => self.file(path),
            Dialog::Load => self.job("Opening profile…", move || {
                Event::Profile(files::load_profile(&path))
            }),
            Dialog::Save => {
                self.note = serde_json::to_vec_pretty(&self.project)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| {
                        std::fs::write(path, bytes)
                            .map_err(|_| "Could not save the profile.".to_owned())
                    })
                    .map(|_| "Saved the profile and image paths.".into());
            }
            Dialog::Png => {
                self.note = self
                    .pixels
                    .with_rgba(|_, _, pixels| {
                        image::save_buffer_with_format(
                            path,
                            pixels,
                            SIZE,
                            SIZE,
                            image::ColorType::Rgba8,
                            image::ImageFormat::Png,
                        )
                        .map_err(|_| "Could not save the PNG.".to_owned())
                        .map(|_| "Exported a 320 × 320 PNG.".into())
                    })
                    .unwrap_or_else(|| Err("No image to export.".into()));
            }
        }
    }
    fn begin_apply(&mut self) {
        if !matches!(self.preview, Some(Ok(None))) {
            self.note = Err("Check the preview and sensor data before applying.".into());
            return;
        }
        // Freeze the visible carousel slide before asking which transfer to make.
        if self.playing {
            self.select(self.shown);
        }
        self.note = Ok(String::new());
        self.panel = Panel::Apply(Delivery::Once);
    }
    fn disable_startup(&mut self) {
        self.note = startup::disable().map(|_| {
            self.session = None;
            "Auto apply disabled. Current LCD playback is unchanged.".into()
        });
        if self.session.is_none() {
            self.startup = startup::status();
        }
        self.panel = Panel::Editor;
    }
    fn confirm(&mut self) {
        if self.busy || !self.connected {
            return;
        }
        let cmd = match self.panel {
            Panel::Stock => Command::Stock,
            Panel::Apply(delivery) => {
                if !matches!(self.preview, Some(Ok(None))) {
                    self.note = Err("Wait for a valid preview before applying.".into());
                    return;
                }
                let project = self.plan(delivery.is_live());
                if let Err(e) = project.ready() {
                    self.note = Err(e);
                    return;
                }
                if let Delivery::LiveStartup { spotify } = delivery {
                    if project.uses_spotify() && !spotify {
                        self.note =
                            Err("Allow Spotify at sign-in before saving this profile.".into());
                        return;
                    }
                    if let Err(e) = self.enable_tray() {
                        self.note = Err(e);
                        return;
                    }
                }
                Command::Apply { project, delivery }
            }
            _ => return,
        };
        // A manual transfer supersedes this session, not its saved sign-in settings.
        self.finish_session(None);
        self.busy = true;
        self.panel = Panel::Editor;
        self.note = Ok("Uploading to LCD…".into());
        self.send(cmd);
    }
    fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut dirty = false;
        while let Ok(event) = self.worker.as_ref().unwrap().events.try_recv() {
            dirty = true;
            match event {
                Event::Preview(id, i, result) => {
                    if self.revision == id {
                        self.shown = if self.playing { i } else { self.index };
                        self.preview = Some(result);
                    }
                }
                Event::Connected(result) => {
                    self.busy = false;
                    self.connected = result.is_ok();
                    self.live = false;
                    match result {
                        Ok(info) => {
                            if self.session.is_some() {
                                // The saved profile owns rotation and brightness, not the power-on defaults.
                                self.mount = Some(info.turns * 3);
                                self.live = true;
                                self.note = Ok("Waiting for live data…".into());
                                self.send(Command::Apply {
                                    project: self.project.clone(),
                                    delivery: Delivery::Resume,
                                });
                            } else {
                                if self.mount.is_none() {
                                    self.mount = Some(info.turns * 3);
                                    self.project.angle = info.turns * 3;
                                    self.project.brightness = info.brightness;
                                }
                                self.note = Ok(String::new());
                            }
                        }
                        Err(e) => {
                            self.finish_session(Some(&e));
                            self.tray = None;
                            self.note = Err(e);
                            if self.hidden {
                                tx.quit();
                            }
                        }
                    }
                    self.preview();
                }
                Event::Media(result) => {
                    self.busy = false;
                    match result {
                        Ok((path, media)) => {
                            self.recent.retain(|p| p != &path);
                            self.recent.insert(0, path.clone());
                            self.edit(|p| {
                                p.mode = Mode::Picture;
                                p.source = Some(path);
                                p.media = Some(media);
                                p.transform = Default::default();
                            });
                            if let Err(e) = files::remember(&self.recent) {
                                self.note = Err(e);
                            }
                        }
                        Err(e) => self.note = Err(e),
                    }
                }
                Event::Profile(result) => {
                    self.busy = false;
                    match result {
                        Ok(project) => {
                            self.project = project;
                            self.select(0);
                        }
                        Err(e) => self.note = Err(e),
                    }
                }
                Event::Lcd(result) => {
                    self.busy = false;
                    self.live = matches!(result, Ok(LcdState::Live | LcdState::LiveSaved(_)));
                    if !self.live {
                        self.finish_session(result.as_ref().err().map(String::as_str));
                        self.tray = None;
                        if self.hidden {
                            tx.quit();
                        }
                    }
                    if matches!(result, Ok(LcdState::StartupSaved) | Err(_)) {
                        self.startup = startup::status();
                    }
                    self.note = result.map(|state| match state {
                        LcdState::SentOnce => "Slide sent once. Live updates are off.".into(),
                        LcdState::StartupSaved => {
                            "Sent to LCD. This image will be restored at sign-in.".into()
                        }
                        LcdState::LiveSaved(session) => {
                            self.session = Some(session);
                            self.startup = startup::Status::Live;
                            "Live startup saved. Close the window to keep updating in the tray."
                                .into()
                        }
                        LcdState::Live => "Live LCD updates started.".into(),
                        LcdState::Stopped => "LCD updates stopped.".into(),
                        LcdState::Restored => {
                            "Built-in liquid temperature display restored.".into()
                        }
                    });
                }
            }
        }
        if dirty {
            tx.instant();
        }
        dirty
    }
}

fn editor_app() -> App<Editor> {
    rune::set_app_icon_resource(1);
    let spec = AppSpec::<Editor> {
        setup: Some(Editor::setup),
        poll: Some(Editor::poll),
        families: ("Segoe UI", "Consolas"),
        ..AppSpec::without_init("Kraken Lite", (888., 626.), ui::view)
    };
    let app = App::new(spec);
    let handle = app.handle();
    app.init(move || Editor::new(handle))
        .color_scheme(ColorScheme::Dark)
        .window_options(WindowOptions::default().resizable(false))
        .cpu_first(CpuFirst::Only)
        .on_open_args(|s, args, _| {
            if !args.args().first().is_some_and(|arg| arg == startup::ARG) {
                s.open_editor();
            }
        })
        .on_close_request(|s, _| {
            if s.tray.is_some() && (s.live || s.busy) {
                s.hide_to_tray();
                rune::CloseResponse::Defer
            } else {
                rune::CloseResponse::Close
            }
        })
        .on_close(|s, tx| {
            s.shutdown();
            tx.quit();
        })
        .on_quit(|s, _| {
            // Windows can terminate a windowless process immediately after the session-end hook,
            // or cancel shutdown and keep the app running. Never wait for a USB or tray thread here.
            s.finish_session(None);
        })
}

fn launch() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let at_sign_in = args.next().is_some_and(|arg| arg == startup::ARG);
    if at_sign_in && args.next().is_some() {
        return Err("Unexpected startup arguments.".into());
    }
    // A second launch activates the existing editor instead of opening a second USB session.
    if LCD_ENABLED && !rune::single_instance("KrakenLite.USB") {
        return Ok(());
    }
    if at_sign_in {
        let Some(live) = startup::run()? else {
            return Ok(()); // A one-shot restore never starts the editor.
        };
        let app = editor_app().windowless().args([]);
        let mut editor = Editor::new(app.handle());
        if let Err(e) = editor.enable_tray() {
            live.session.finish(Some(&e))?;
            return Err(e);
        }
        editor.project = live.project;
        editor.session = Some(live.session);
        editor.startup = startup::Status::Live;
        editor.hidden = true;
        app.with_state(editor).run();
    } else {
        editor_app().run();
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    match launch() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotify_requires_consent_and_busy_editor_can_exit() {
        let mut rt = editor_app().headless_runtime((888., 626.), rune::Env::new(true, 1.));
        rt.frame(0.);
        assert!(!rt.state.connected);
        assert_eq!(rt.find("Connect").is_some(), LCD_ENABLED);
        let (x, y) = rt.find("Spotify").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.page().mode, Mode::Spotify);
        assert!(!rt.state.page().spotify_on);
        assert!(rt.state.page().ready().is_err());
        let (x, y) = rt.find("Image / GIF").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.page().mode, Mode::Picture);
        assert!(rt.find("image-url").is_some());
        assert!(rt.find("Open KLIPY externally").is_some());
        rt.update(|s, _| {
            s.busy = true;
            s.connected = true;
        });
        assert_eq!(rt.request_close(), rune::CloseResponse::Close);
    }

    #[test]
    fn long_image_url_scrolls_without_moving_the_download_button_or_tabs() {
        let mut rt = editor_app().headless_runtime((888., 626.), rune::Env::new(true, 1.));
        rt.frame(0.);
        rt.click("Image / GIF");
        let layout = |rt: &rune::Runtime<Editor>| {
            let elements = rt.elements();
            [
                "image-url",
                "Download",
                "Open KLIPY externally",
                "Library",
                "Effects",
            ]
            .map(|key| {
                let node = elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap();
                let [x, _, w, _] = node.rect;
                assert!(x >= 0. && w > 0. && x + w <= 888., "{key}: {:?}", node.rect);
                [x, w]
            })
        };
        let before = layout(&rt);
        rt.click("image-url");
        let url = format!(
            "https://static2.klipy.com/ii/{}/6d/6f/preview.gif?token={}",
            "ab".repeat(32),
            "a".repeat(1024)
        );
        rt.paste(url.clone());
        rt.frame(0.016);
        assert_eq!(rt.state.image_url.text, url);
        assert_eq!(layout(&rt), before);
        let field = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("image-url"))
            .unwrap();
        assert_eq!(field.edit_range, Some([url.len(); 2]));
        assert!(
            field.single_line_scroll > 0.,
            "Expected a scrolled field: {:?}",
            field.rect
        );
        let [x, _, width, _] = field.rect;
        let [caret, ..] = field.caret.unwrap();
        assert!((x..=x + width).contains(&caret));

        // Exercise the loaded GIF layout offline, without modifying the image library.
        let mut gif = gif::Encoder::new(Vec::new(), 1, 1, &[0, 0, 0, 255, 255, 255]).unwrap();
        for index in [0, 1] {
            gif.write_frame(&gif::Frame::from_indexed_pixels(1, 1, vec![index], None))
                .unwrap();
        }
        let data = gif.into_inner().unwrap();
        rt.update(|s, _| {
            s.edit(|p| {
                p.media = Some(Arc::new(media::Media::from_bytes(&data).unwrap()));
                p.source = Some("Kraken-sample.gif".into());
            })
        });
        rt.frame(0.016);
        assert_eq!(layout(&rt), before);
        rt.click("Effects");
        assert_eq!(rt.state.page().mode, Mode::Effects);
        rt.click("Image / GIF");
        assert_eq!(rt.state.image_url.text, url);
        assert_eq!(layout(&rt), before);
        assert_eq!(rt.request_close(), rune::CloseResponse::Close);
    }

    #[cfg(feature = "experimental-lcd")]
    #[test]
    fn apply_freezes_the_visible_slide_and_does_not_remember_live_consent() {
        let mut rt = editor_app().headless_runtime((888., 626.), rune::Env::new(true, 1.));
        rt.frame(0.);
        assert!(rt.find("Apply to LCD").is_none());
        rt.update(|s, _| {
            s.project.pages.push(Page {
                mode: Mode::Effects,
                ..Page::default()
            });
            s.playing = true;
            s.shown = 1;
            s.preview = Some(Ok(None));
            s.begin_apply();
        });
        rt.frame(0.016);
        assert!(!rt.state.playing);
        assert_eq!(rt.state.plan(false).pages.len(), 1);
        assert_eq!(rt.state.plan(false).pages[0].mode, Mode::Effects);
        assert_eq!(rt.state.plan(true).pages.len(), 2);
        for key in ["Live updates", "Cancel"] {
            let (x, y) = rt.find(key).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
            if key == "Live updates" {
                assert!(matches!(rt.state.panel, Panel::Apply(Delivery::Live)));
            }
        }
        assert!(matches!(rt.state.panel, Panel::Editor));
        rt.update(|s, _| {
            s.preview = Some(Ok(None));
            s.begin_apply();
        });
        rt.frame(0.016);
        assert!(matches!(rt.state.panel, Panel::Apply(Delivery::Once)));
        assert!(rt.find("Send once").is_some());
        assert!(!rt.state.connected);
        assert_eq!(rt.request_close(), rune::CloseResponse::Close);
    }

    #[cfg(feature = "experimental-lcd")]
    #[test]
    fn startup_single_image_uses_one_shot_and_cancel_discards_consent() {
        let mut rt = editor_app().headless_runtime((888., 626.), rune::Env::new(true, 1.));
        rt.frame(0.);
        rt.update(|s, _| s.panel = Panel::Apply(Delivery::Once));
        rt.frame(0.016);
        assert!(rt.find("Auto apply on startup").is_none());
        rt.click("Cancel");
        rt.click("Image / GIF");
        rt.update(|s, _| {
            s.preview = Some(Ok(None));
            s.begin_apply();
        });
        rt.frame(0.016);
        rt.click("Auto apply on startup");
        assert!(matches!(rt.state.panel, Panel::Apply(Delivery::Startup)));
        for item in rt.elements().iter().filter(|e| e.focusable) {
            let [x, y, w, h] = item.rect;
            assert!(
                x >= 0. && y >= 0. && x + w <= 888. && y + h <= 626.,
                "{:?}: {:?}",
                item.key,
                item.rect
            );
        }
        rt.click("Live updates");
        assert!(matches!(rt.state.panel, Panel::Apply(Delivery::Live)));
        assert!(rt.find("Auto apply on startup").is_none());
        rt.click("Live updates");
        assert!(matches!(rt.state.panel, Panel::Apply(Delivery::Once)));
        rt.click("Auto apply on startup");
        rt.click("Cancel");
        assert!(matches!(rt.state.panel, Panel::Editor));
        assert!(!rt.state.connected);
        assert_eq!(rt.request_close(), rune::CloseResponse::Close);
    }

    #[cfg(feature = "experimental-lcd")]
    #[test]
    fn startup_live_requires_a_new_choice_and_separate_spotify_consent() {
        let mut rt = editor_app().headless_runtime((888., 626.), rune::Env::new(true, 1.));
        rt.frame(0.);
        rt.update(|s, _| {
            s.project.pages.push(Page {
                mode: Mode::Spotify,
                spotify_on: true,
                ..Default::default()
            });
            s.preview = Some(Ok(None));
            s.begin_apply();
        });
        rt.frame(0.016);
        rt.click("Live updates");
        assert!(rt.find("Start live").is_some());
        rt.click("Auto apply on startup");
        assert!(rt.find("Start live").is_none());
        rt.click("Allow Spotify cover art at sign-in");
        assert!(rt.find("Start live").is_some());
        assert!(matches!(
            rt.state.panel,
            Panel::Apply(Delivery::LiveStartup { spotify: true })
        ));
        for item in rt.elements().iter().filter(|e| e.focusable) {
            let [x, y, w, h] = item.rect;
            assert!(
                x >= 0. && y >= 0. && x + w <= 888. && y + h <= 626.,
                "{:?}: {:?}",
                item.key,
                item.rect
            );
        }
        rt.click("Auto apply on startup");
        rt.click("Auto apply on startup");
        assert!(rt.find("Start live").is_none());
        rt.click("Live updates");
        assert!(matches!(rt.state.panel, Panel::Apply(Delivery::Once)));
        rt.click("Cancel");
        assert!(!rt.state.connected && rt.state.tray.is_none());
        assert_eq!(rt.request_close(), rune::CloseResponse::Close);
    }

    #[cfg(feature = "experimental-lcd")]
    #[test]
    fn startup_clock_can_run_live_without_spotify_or_a_saved_profile() {
        let mut rt = editor_app().headless_runtime((888., 626.), rune::Env::new(true, 1.));
        rt.frame(0.);
        rt.update(|s, _| {
            s.preview = Some(Ok(None));
            s.begin_apply();
        });
        rt.frame(0.016);
        rt.click("Live updates");
        rt.click("Auto apply on startup");
        assert!(matches!(
            rt.state.panel,
            Panel::Apply(Delivery::LiveStartup { spotify: false })
        ));
        assert!(rt.find("Allow Spotify cover art at sign-in").is_none());
        assert!(rt.find("Start live").is_some());
        rt.click("Cancel");
        assert!(!rt.state.connected);
        assert_eq!(rt.request_close(), rune::CloseResponse::Close);
    }

    #[cfg(feature = "experimental-lcd")]
    #[test]
    fn startup_can_be_disabled_offline_after_an_interruption() {
        let mut rt = editor_app().headless_runtime((888., 626.), rune::Env::new(true, 1.));
        rt.frame(0.);
        rt.update(|s, _| {
            s.startup = startup::Status::Paused("The startup transfer failed.".into());
            s.panel = Panel::Startup;
        });
        rt.frame(0.016);
        assert!(!rt.state.connected);
        let elements = rt.elements();
        for key in ["Startup: Paused", "Save profile", "Disable auto apply"] {
            let item = elements
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap();
            let [x, y, w, h] = item.rect;
            assert!(
                !item.disabled && x + w <= 888. && y + h <= 626.,
                "{key}: {:?}",
                item.rect
            );
        }
        rt.click("Back");
        assert!(matches!(rt.state.panel, Panel::Editor));
        assert_eq!(rt.request_close(), rune::CloseResponse::Close);
    }

    #[test]
    fn stock_presets_do_not_replace_custom_layout_or_connect_to_usb() {
        use project::{Layout, Metric, StockFace};
        let mut rt = editor_app().headless_runtime((888., 626.), rune::Env::new(true, 1.));
        rt.frame(0.);
        for key in ["Metrics", "Stacked", "CAM Stock", "Dual", "Liquid"] {
            let (x, y) = rt
                .find(key)
                .unwrap_or_else(|| panic!("Missing control: {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
        }
        assert_eq!(rt.state.page().stock.face, StockFace::Liquid);
        assert_eq!(rt.state.page().metrics(), &[Metric::Liquid]);
        let (x, y) = rt.find("Metrics").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.page().layout, Layout::Rows);
        assert_eq!(rt.state.page().metrics().len(), 2);
        assert!(!rt.state.connected);
        assert_eq!(rt.request_close(), rune::CloseResponse::Close);
    }
}
