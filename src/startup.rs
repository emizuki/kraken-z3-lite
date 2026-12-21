//! Per-user sign-in restore: a standalone LCD frame or a private live profile, never both.
use crate::{
    device::{self, Device},
    files,
    project::{Mode, Project},
};
use std::{
    env, fs,
    io::{self, Read, Write},
    mem::size_of_val,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
            RegSetKeyValueW,
        },
    },
    core::w,
};

pub const ARG: &str = "--apply-startup";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const IMAGE: &str = "startup.bin";
const TEMP: &str = "startup.tmp";
const HEADER_BYTES: usize = 6;
const OVERHEAD: usize = HEADER_BYTES + size_of::<u32>();
const GUARD: &str = "startup-paused.txt";
const INVALID: &str = "The saved startup data is incomplete or damaged. Apply it again.";
const INTERRUPTED: &str = "The previous startup session was interrupted.";
const SPOTIFY_REQUIRED: &str = "Allow Spotify at sign-in to save this live profile.";

#[derive(Debug, PartialEq)]
enum Kind {
    Image {
        gif: bool,
        brightness: u8,
        turns: u8,
    },
    Live {
        spotify: bool,
    },
}

impl Kind {
    fn header(&self) -> [u8; HEADER_BYTES] {
        match *self {
            Self::Image {
                gif,
                brightness,
                turns,
            } => [b'K', b'L', 1, gif as u8, brightness, turns],
            Self::Live { spotify } => [b'K', b'L', 2, spotify as u8, 0, 0],
        }
    }
    fn read(file: &mut fs::File) -> Result<Self, String> {
        let mut header = [0; HEADER_BYTES];
        file.read_exact(&mut header).map_err(file_error)?;
        match header {
            [
                b'K',
                b'L',
                1,
                gif @ 0..=1,
                brightness @ 0..=100,
                turns @ 0..=3,
            ] => Ok(Self::Image {
                gif: gif != 0,
                brightness,
                turns,
            }),
            [b'K', b'L', 2, spotify @ 0..=1, 0, 0] => Ok(Self::Live {
                spotify: spotify != 0,
            }),
            _ => Err(INVALID.into()),
        }
    }
}

/// A persistent guard, deliberately not cleared by Drop or a process crash.
#[derive(Debug)]
pub struct Session(PathBuf);
impl Session {
    pub fn finish(self, error: Option<&str>) -> Result<(), String> {
        match error {
            Some(reason) => fs::write(self.0, reason).map_err(file_error),
            None => remove(self.0),
        }
    }
}

pub struct Live {
    pub project: Project,
    pub session: Session,
}

pub enum Status {
    Off,
    On,
    Live,
    Paused(String),
}

struct Store {
    dir: PathBuf,
    key: Vec<u16>,
}

fn local() -> Store {
    Store::new(files::storage(), RUN)
}

fn command(exe: &Path) -> Result<Vec<u16>, String> {
    let cmd: Vec<_> = "\""
        .encode_utf16()
        .chain(exe.as_os_str().encode_wide())
        .chain("\" ".encode_utf16())
        .chain(ARG.encode_utf16())
        .chain([0])
        .collect();
    if cmd.len() > 260 {
        return Err("Move Kraken Lite to a shorter path before enabling startup.".into());
    }
    Ok(cmd)
}

fn windows_error(code: u32) -> String {
    format!(
        "Windows startup settings: {}",
        io::Error::from_raw_os_error(code as i32)
    )
}
fn file_error(e: io::Error) -> String {
    format!("Startup data: {e}")
}
fn remove(path: PathBuf) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(file_error(e)),
    }
}

impl Store {
    fn new(dir: PathBuf, key: &str) -> Self {
        Self {
            dir,
            key: key.encode_utf16().chain([0]).collect(),
        }
    }
    fn registered(&self) -> Result<bool, String> {
        let mut value = [0u16; 260];
        let mut len = size_of_val(&value) as u32;
        // The registry API takes buffer sizes in bytes, including the UTF-16 terminator.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                self.key.as_ptr(),
                w!("KrakenLite.AutoApply"),
                RRF_RT_REG_SZ,
                null_mut(),
                value.as_mut_ptr().cast(),
                &mut len,
            )
        };
        match code {
            ERROR_FILE_NOT_FOUND => return Ok(false),
            ERROR_SUCCESS => (),
            _ => return Err(windows_error(code)),
        }
        if value[..len as usize / 2] != command(&env::current_exe().map_err(file_error)?)? {
            return Err("Startup is registered to a different copy of Kraken Lite. Disable it here or save new startup settings.".into());
        }
        Ok(true)
    }
    fn status(&self) -> Status {
        match self.registered() {
            Ok(false) => Status::Off,
            Err(e) => Status::Paused(e),
            Ok(true) => match fs::read_to_string(self.dir.join(GUARD)) {
                Ok(reason) => Status::Paused(reason),
                Err(e) if e.kind() != io::ErrorKind::NotFound => Status::Paused(file_error(e)),
                _ => match fs::File::open(self.dir.join(IMAGE))
                    .map_err(file_error)
                    .and_then(|mut f| Kind::read(&mut f))
                {
                    Ok(Kind::Image { .. }) => Status::On,
                    Ok(Kind::Live { .. }) => Status::Live,
                    Err(e) => Status::Paused(e),
                },
            },
        }
    }
    fn disable(&self) -> Result<(), String> {
        let code = unsafe {
            RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                self.key.as_ptr(),
                w!("KrakenLite.AutoApply"),
            )
        };
        if !matches!(code, ERROR_SUCCESS | ERROR_FILE_NOT_FOUND) {
            return Err(windows_error(code));
        }
        remove(self.dir.join(IMAGE))?;
        remove(self.dir.join(TEMP))?;
        remove(self.dir.join(GUARD))
    }
    fn save(&self, gif: bool, brightness: u8, turns: u8, bytes: &[u8]) -> Result<(), String> {
        self.write(
            Kind::Image {
                gif,
                brightness,
                turns,
            },
            bytes,
        )
    }
    fn save_live(&self, project: &Project, spotify: bool) -> Result<Session, String> {
        project.ready()?;
        if !project.needs_updates() {
            return Err("Use Send once for a single image or GIF.".into());
        }
        if project.uses_spotify() && !spotify {
            return Err(SPOTIFY_REQUIRED.into());
        }
        if project.pages.iter().any(|p| {
            p.mode == Mode::Picture && !p.source.as_deref().is_some_and(files::local_image)
        }) {
            return Err("Live startup requires local image files.".into());
        }
        let data = serde_json::to_vec(project).map_err(|_| "Could not save the live profile.")?;
        if data.len() > files::PROFILE_LIMIT {
            return Err("The profile is too large.".into());
        }
        self.write(
            Kind::Live {
                spotify: project.uses_spotify(),
            },
            &data,
        )?;
        self.guard()
    }
    fn write(&self, kind: Kind, bytes: &[u8]) -> Result<(), String> {
        let cmd = command(&env::current_exe().map_err(file_error)?)?;
        fs::create_dir_all(&self.dir).map_err(file_error)?;
        let temp = self.dir.join(TEMP);
        // A versioned header and a checksum cover both settings and payload. Never expose a partial image.
        let header = kind.header();
        let mut file = fs::File::create(&temp).map_err(file_error)?;
        file.write_all(&header)
            .and_then(|_| file.write_all(bytes))
            .and_then(|_| file.write_all(&checksum(&header, bytes)))
            .and_then(|_| file.sync_all())
            .map_err(file_error)?;
        drop(file);
        fs::rename(&temp, self.dir.join(IMAGE)).map_err(file_error)?;
        let code = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                self.key.as_ptr(),
                w!("KrakenLite.AutoApply"),
                REG_SZ,
                cmd.as_ptr().cast(),
                size_of_val(cmd.as_slice()) as u32,
            )
        };
        if code != ERROR_SUCCESS {
            let message = windows_error(code);
            // An older registration may still exist. Do not let it apply an unconfirmed replacement.
            fs::write(self.dir.join(GUARD), &message).map_err(file_error)?;
            return Err(message);
        }
        remove(self.dir.join(GUARD))
    }
    fn guard(&self) -> Result<Session, String> {
        // Create and flush the sentinel before USB access. A crash or failed upload must not
        // repeat on every sign-in. Only a successful explicit save re-arms a paused entry.
        let path = self.dir.join(GUARD);
        let mut guard = fs::File::create_new(&path).map_err(file_error)?;
        guard
            .write_all(INTERRUPTED.as_bytes())
            .and_then(|_| guard.sync_all())
            .map_err(file_error)?;
        Ok(Session(path))
    }
    fn restore(
        &self,
        send: impl FnOnce(bool, u8, u8, &[u8]) -> Result<(), String>,
    ) -> Result<Option<Live>, String> {
        if !self.registered()? {
            return Ok(None);
        }
        let session = self.guard()?;
        let result = self.load().and_then(|(kind, bytes)| match kind {
            Kind::Image {
                gif,
                brightness,
                turns,
            } => {
                device::image_header(gif, &bytes)?;
                send(gif, brightness, turns, &bytes)?;
                Ok(None)
            }
            Kind::Live { spotify } => {
                let mut project = files::decode_profile(&bytes)?;
                if !project.needs_updates() || project.uses_spotify() != spotify {
                    return Err(INVALID.into());
                }
                // Only this private header carries consent. Imported JSON never grants it.
                if spotify {
                    for page in &mut project.pages {
                        page.spotify_on = page.mode == Mode::Spotify;
                    }
                }
                project.ready()?;
                Ok(Some(project))
            }
        });
        match result {
            Ok(Some(project)) => Ok(Some(Live { project, session })),
            Ok(None) => session.finish(None).map(|_| None),
            Err(e) => {
                session.finish(Some(&e))?;
                Err(e)
            }
        }
    }
    fn load(&self) -> Result<(Kind, Vec<u8>), String> {
        let mut file = fs::File::open(self.dir.join(IMAGE)).map_err(file_error)?;
        let kind = Kind::read(&mut file)?;
        let limit = match kind {
            Kind::Image { .. } => device::MAX_IMAGE_BYTES,
            Kind::Live { .. } => files::PROFILE_LIMIT,
        };
        let len = file.metadata().map_err(file_error)?.len();
        if !(OVERHEAD as u64..=(limit + OVERHEAD) as u64).contains(&len) {
            return Err(INVALID.into());
        }
        let mut bytes = vec![0; len as usize - OVERHEAD];
        let mut sum = [0; 4];
        file.read_exact(&mut bytes)
            .and_then(|_| file.read_exact(&mut sum))
            .map_err(file_error)?;
        if checksum(&kind.header(), &bytes) != sum {
            return Err(INVALID.into());
        }
        Ok((kind, bytes))
    }
}

fn checksum(header: &[u8], payload: &[u8]) -> [u8; 4] {
    let mut crc = crc32fast::Hasher::new();
    crc.update(header);
    crc.update(payload);
    crc.finalize().to_le_bytes()
}

pub fn status() -> Status {
    if crate::LCD_ENABLED {
        local().status()
    } else {
        Status::Off
    }
}
pub fn disable() -> Result<(), String> {
    local().disable()
}
pub fn save(gif: bool, brightness: u8, turns: u8, bytes: &[u8]) -> Result<(), String> {
    local().save(gif, brightness, turns, bytes)
}
pub fn save_live(project: &Project, spotify: bool) -> Result<Session, String> {
    local().save_live(project, spotify)
}
pub fn run() -> Result<Option<Live>, String> {
    if !crate::LCD_ENABLED {
        return Err("USB access is disabled in this build.".into());
    }
    local().restore(|gif, brightness, turns, bytes| {
        let mut device = Device::open()?;
        device.configure(brightness, turns)?;
        device.upload(gif, bytes)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::RegDeleteKeyW;

    #[test]
    fn sign_in_command_quotes_portable_paths_and_rejects_truncation() {
        let exe = Path::new(r"C:\User Files\Kraken Lite\KrakenLite-USB.exe");
        assert_eq!(
            String::from_utf16(&command(exe).unwrap()).unwrap(),
            "\"C:\\User Files\\Kraken Lite\\KrakenLite-USB.exe\" --apply-startup\0"
        );
        assert!(command(Path::new(&"a".repeat(260))).is_err());
    }

    #[test]
    fn sign_in_restores_only_saved_payload_and_pauses_after_errors() {
        // Isolate both the files and the registry value. Never use the Windows Run key or a USB device.
        let id = format!(
            "KrakenLiteTest-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let store = Store::new(env::temp_dir().join(&id), &format!(r"Software\{id}"));
        struct Cleanup<'a>(&'a Store);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, self.0.key.as_ptr()) };
                let _ = fs::remove_dir_all(&self.0.dir);
            }
        }
        let _cleanup = Cleanup(&store);
        let blocked = |_: bool, _: u8, _: u8, _: &[u8]| -> Result<(), String> {
            panic!("Unexpected LCD transfer")
        };
        assert!(matches!(store.status(), Status::Off));
        assert!(store.restore(blocked).unwrap().is_none());
        let image = vec![0x48; 320 * 320 * 4];
        store.save(false, 65, 2, &image).unwrap();
        assert!(matches!(store.status(), Status::On));
        let mut restored = None;
        store
            .restore(|gif, brightness, turns, data| {
                assert_eq!(data, image);
                restored = Some((gif, brightness, turns));
                Ok(())
            })
            .unwrap();
        assert_eq!(restored, Some((false, 65, 2)));
        assert!(matches!(store.status(), Status::On));
        fs::remove_file(store.dir.join(IMAGE)).unwrap();
        assert!(matches!(store.status(), Status::Paused(_)));
        assert!(store.restore(blocked).is_err());
        store.save(false, 65, 2, &image).unwrap();
        fs::write(store.dir.join(GUARD), INTERRUPTED).unwrap();
        assert!(store.restore(blocked).is_err());
        assert!(matches!(store.status(), Status::Paused(_)));

        let mut writer =
            gif::Encoder::new(Vec::new(), 320, 320, &[0, 0, 0, 255, 255, 255]).unwrap();
        for pixel in [0, 1] {
            writer
                .write_frame(&gif::Frame::from_indexed_pixels(
                    320,
                    320,
                    vec![pixel; 320 * 320],
                    None,
                ))
                .unwrap();
        }
        let gif = writer.into_inner().unwrap();
        store.save(true, 90, 1, &gif).unwrap();
        assert!(
            store
                .restore(|animated, brightness, turns, data| {
                    assert_eq!(
                        (animated, brightness, turns, data),
                        (true, 90, 1, gif.as_slice())
                    );
                    Err("Kraken Z not found.".into())
                })
                .is_err()
        );
        assert!(
            matches!(store.status(), Status::Paused(reason) if reason == "Kraken Z not found.")
        );
        assert!(store.restore(blocked).is_err());
        store.save(true, 90, 1, &gif).unwrap();
        let mut damaged = fs::read(store.dir.join(IMAGE)).unwrap();
        damaged[15] ^= 1;
        fs::write(store.dir.join(IMAGE), damaged).unwrap();
        assert!(matches!(store.restore(blocked), Err(e) if e == INVALID));

        let mut profile = Project::default();
        profile.angle = 7;
        profile.brightness = 61;
        profile.pages[0].mode = Mode::Clock;
        profile.pages[0].seconds = 4;
        let mut effect = profile.pages[0].clone();
        effect.mode = Mode::Effects;
        profile.pages.push(effect);
        let current = store.save_live(&profile, false).unwrap();
        assert!(store.restore(blocked).is_err());
        current.finish(None).unwrap();
        assert!(matches!(store.status(), Status::Live));
        let live = store.restore(blocked).unwrap().unwrap();
        assert_eq!((live.project.brightness, live.project.angle), (61, 7));
        assert_eq!(live.project.pages[0].mode, Mode::Clock);
        assert_eq!(live.project.pages[1].mode, Mode::Effects);
        assert_eq!(live.project.slide(std::time::Duration::from_secs(4)).0, 1);
        // Inject only the saved session after setup: no hardware scan can run in this test.
        let mut rt = crate::editor_app()
            .windowless()
            .headless_runtime((888., 626.), rune::Env::new(true, 1.));
        rt.frame(0.);
        rt.update(|s, _| {
            s.session = Some(live.session);
            s.hidden = true;
            s.live = true;
            s.worker
                .as_ref()
                .unwrap()
                .sink
                .send(crate::Event::Lcd(Err("Connection lost".into())));
        });
        rt.frame(0.016);
        assert!(!rt.state.live && rt.state.session.is_none());
        rt.request_quit(rune::QuitReason::User);
        assert!(matches!(store.status(), Status::Paused(reason) if reason == "Connection lost"));
        assert!(store.restore(blocked).is_err());

        profile.pages[1].mode = Mode::Spotify;
        profile.pages[1].spotify_on = true;
        assert_eq!(
            store.save_live(&profile, false).unwrap_err(),
            SPOTIFY_REQUIRED
        );
        store
            .save_live(&profile, true)
            .unwrap()
            .finish(None)
            .unwrap();
        let live = store.restore(blocked).unwrap().unwrap();
        assert!(!live.project.pages[0].spotify_on && live.project.pages[1].spotify_on);
        live.session.finish(None).unwrap();

        let path = store.dir.join("Picture.gif");
        fs::write(&path, &gif).unwrap();
        let page = &mut profile.pages[1];
        page.mode = Mode::Picture;
        page.spotify_on = false;
        page.media = Some(std::sync::Arc::new(
            crate::media::Media::load(&path).unwrap(),
        ));
        page.source = Some(path.clone());
        store
            .save_live(&profile, false)
            .unwrap()
            .finish(None)
            .unwrap();
        let live = store.restore(blocked).unwrap().unwrap();
        assert!(live.project.pages[1].media.as_ref().unwrap().animated());
        let mut rt = crate::editor_app()
            .windowless()
            .headless_runtime((888., 626.), rune::Env::new(true, 1.));
        rt.frame(0.);
        rt.update(|s, _| {
            s.session = Some(live.session);
            s.hidden = true;
            s.live = true;
        });
        assert_eq!(
            rt.request_quit(rune::QuitReason::SessionEnd),
            rune::QuitResponse::Quit
        );
        assert!(matches!(store.status(), Status::Live));
        fs::remove_file(path).unwrap();
        assert!(store.restore(blocked).is_err());
        assert!(matches!(store.status(), Status::Paused(_)));

        store.save(true, 90, 1, &gif).unwrap();
        assert!(matches!(store.status(), Status::On));
        assert!(
            store
                .restore(|animated, _, _, data| {
                    assert!(animated && data == gif);
                    Ok(())
                })
                .unwrap()
                .is_none()
        );
        store.disable().unwrap();
        assert!(matches!(store.status(), Status::Off));
        assert!(!store.dir.join(IMAGE).exists() && !store.dir.join(GUARD).exists());
        assert!(store.restore(blocked).unwrap().is_none());
    }
}
