//! Read cover art from the Windows media session only after explicit opt-in.
use crate::media::Media;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use windows::{
    Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionMediaProperties as Track,
    },
    Storage::Streams::DataReader,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{HSTRING, Result as WinResult},
};

pub const NONE: &str = "Play a track in Spotify for Windows.";

// The worker owns both the WinRT initialization and the session manager. Drop the manager first.
struct Runtime;
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}
pub struct Spotify {
    manager: Manager,
    cache: Option<([HSTRING; 3], Arc<Media>, Instant)>,
    _runtime: Runtime,
}
impl Spotify {
    pub fn open() -> Result<Self, String> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
            .map_err(|_| "Could not initialize the Windows Runtime.")?;
        let runtime = Runtime;
        let manager = Manager::RequestAsync()
            .and_then(|op| op.join())
            .map_err(|_| "Windows denied access to the current track.")?;
        Ok(Self {
            manager,
            cache: None,
            _runtime: runtime,
        })
    }
    fn track(&self) -> WinResult<Option<Track>> {
        let sessions = self.manager.GetSessions()?;
        for i in 0..sessions.Size()? {
            let session = sessions.GetAt(i)?;
            let name = session
                .SourceAppUserModelId()?
                .to_string_lossy()
                .to_ascii_lowercase();
            if name == "spotify.exe"
                || name == "spotify"
                || name.starts_with("spotifyab.spotifymusic_")
            {
                return session.TryGetMediaPropertiesAsync()?.join().map(Some);
            }
        }
        Ok(None)
    }
    pub fn cover(&mut self) -> Result<Option<Arc<Media>>, String> {
        if let Some((_, photo, at)) = &self.cache
            && at.elapsed() < Duration::from_millis(900)
        {
            return Ok(Some(photo.clone()));
        }
        let Some(song) = self
            .track()
            .map_err(|_| "Could not read the Windows media session.")?
        else {
            self.cache = None;
            return Ok(None);
        };
        let id = [song.Title(), song.Artist(), song.AlbumTitle()].map(Result::unwrap_or_default);
        if let Some((previous, photo, at)) = &mut self.cache
            && *previous == id
        {
            *at = Instant::now();
            return Ok(Some(photo.clone()));
        }
        let bytes = thumbnail(&song).map_err(|_| "No cover art available for this track.")?;
        let cover = Arc::new(Media::from_bytes(&bytes)?);
        self.cache = Some((id, cover.clone(), Instant::now()));
        Ok(Some(cover))
    }
}
fn thumbnail(song: &Track) -> WinResult<Vec<u8>> {
    let stream = song.Thumbnail()?.OpenReadAsync()?.join()?;
    let len = stream.Size()?;
    if !(1..=12 * 1024 * 1024).contains(&len) {
        return Err(windows::core::Error::empty());
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    let n = reader.LoadAsync(len as u32)?.join()?;
    if n as u64 != len {
        return Err(windows::core::Error::empty());
    }
    let mut bytes = vec![0; len as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}
