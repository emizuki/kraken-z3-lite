use crate::{
    media::Media,
    project::{Mode, Project},
};
use std::{
    ffi::{OsString, c_void},
    fs,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::Arc,
};
use url::Url;
use windows_sys::{
    Win32::{
        Networking::WinHttp::*,
        UI::{
            Controls::Dialogs::*, Input::KeyboardAndMouse::GetActiveWindow, Shell::ShellExecuteW,
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::w,
};

#[derive(Clone, Copy)]
pub enum Dialog {
    Image,
    Load,
    Save,
    Png,
}

pub fn open_klipy() -> Result<String, String> {
    // Only the fixed catalog URL goes to the shell, never user-supplied text.
    let result = unsafe {
        ShellExecuteW(
            GetActiveWindow(),
            w!("open"),
            w!("https://klipy.com/"),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        Err("Could not open KLIPY in your default browser.".into())
    } else {
        Ok("Copy a direct HTTPS image URL from your browser, then paste it here.".into())
    }
}

pub fn pick(kind: Dialog) -> Option<PathBuf> {
    let save = matches!(kind, Dialog::Save | Dialog::Png);
    let (filter, ext) = match kind {
        Dialog::Image => (
            w!("Images and GIFs\0*.gif;*.png;*.jpg;*.jpeg;*.webp\0\0"),
            null(),
        ),
        Dialog::Png => (w!("PNG image\0*.png\0\0"), w!("png")),
        _ => (w!("Kraken Lite profile\0*.json\0\0"), w!("json")),
    };
    let mut buffer = vec![0u16; 32768];
    // SAFETY: the modal dialog borrows the active HWND and the UTF-16 buffers only during this call.
    let success = unsafe {
        let mut d = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: GetActiveWindow(),
            lpstrFilter: filter,
            lpstrFile: buffer.as_mut_ptr(),
            nMaxFile: buffer.len() as u32,
            lpstrDefExt: ext,
            Flags: OFN_EXPLORER
                | OFN_NOCHANGEDIR
                | OFN_HIDEREADONLY
                | OFN_PATHMUSTEXIST
                | if save {
                    OFN_OVERWRITEPROMPT
                } else {
                    OFN_FILEMUSTEXIST
                },
            ..Default::default()
        };
        if save {
            GetSaveFileNameW(&mut d)
        } else {
            GetOpenFileNameW(&mut d)
        }
    };
    if success == 0 {
        return None;
    }
    let end = buffer.iter().position(|c| *c == 0)?;
    Some(OsString::from_wide(&buffer[..end]).into())
}
fn swap_rb(color: u32) -> u32 {
    (color & 0xff00) | ((color & 255) << 16) | ((color >> 16) & 255)
}
pub fn choose_color(rgb: u32) -> Option<u32> {
    let mut colors = [0u32; 16];
    // SAFETY: all buffers live until the synchronous Windows dialog has closed.
    unsafe {
        let mut d = CHOOSECOLORW {
            lStructSize: size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: GetActiveWindow(),
            rgbResult: swap_rb(rgb),
            lpCustColors: colors.as_mut_ptr(),
            Flags: CC_FULLOPEN | CC_RGBINIT,
            ..Default::default()
        };
        (ChooseColorW(&mut d) != 0).then(|| swap_rb(d.rgbResult))
    }
}

pub(crate) fn storage() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("KrakenLite")
}
pub fn recent() -> Vec<PathBuf> {
    fs::read(storage().join("images.json"))
        .ok()
        .and_then(|v| serde_json::from_slice(&v).ok())
        .unwrap_or_default()
}
pub fn remember(paths: &[PathBuf]) -> Result<(), String> {
    let dir = storage();
    fs::create_dir_all(&dir)
        .and_then(|_| fs::write(dir.join("images.json"), serde_json::to_vec(paths)?))
        .map_err(|_| "Could not save recent images.".into())
}

pub const PROFILE_LIMIT: usize = 512 * 1024;

pub fn load_profile(path: &Path) -> Result<Project, String> {
    if fs::metadata(path).map_err(|_| "Profile not found.")?.len() > PROFILE_LIMIT as u64 {
        return Err("The profile is too large.".into());
    }
    decode_profile(&fs::read(path).map_err(|_| "Could not open the profile.")?)
}

pub fn local_image(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
}

pub fn decode_profile(bytes: &[u8]) -> Result<Project, String> {
    let mut project = Project::parse(bytes)?;
    let mut opened = std::collections::HashMap::new();
    for page in &mut project.pages {
        if page.mode != Mode::Picture {
            page.source = None;
            continue;
        }
        if let Some(path) = &page.source {
            if !local_image(path) {
                return Err("Profiles must use local image paths.".into());
            }
            if !opened.contains_key(path) {
                opened.insert(path.clone(), Arc::new(Media::load(path)?));
            }
            page.media = opened.get(path).cloned();
        }
    }
    Ok(project)
}

struct Http(*mut c_void);
impl Http {
    fn checked(handle: *mut c_void) -> Result<Self, String> {
        if handle.is_null() {
            Err("Could not open the image URL.".into())
        } else {
            Ok(Self(handle))
        }
    }
}
impl Drop for Http {
    fn drop(&mut self) {
        // SAFETY: Http owns this non-null WinHTTP handle.
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
fn download(url: &str) -> Result<Vec<u8>, String> {
    let u = Url::parse(url).map_err(|_| "Invalid image URL.")?;
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() {
        return Err("Only HTTPS image URLs are supported.".into());
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let host = wide(u.host_str().ok_or("Missing host name.")?);
    let path = wide(&u[url::Position::BeforePath..url::Position::AfterQuery]);
    let ok = |n: i32| {
        if n == 0 {
            Err("Could not download the image over HTTPS.")
        } else {
            Ok(())
        }
    };
    // SAFETY: synchronous WinHTTP, handles outlive requests and all passed buffers are sized below.
    unsafe {
        let session = Http::checked(WinHttpOpen(
            w!("KrakenLite/0.1"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        ok(WinHttpSetTimeouts(session.0, 5000, 5000, 10000, 10000))?;
        let conn = Http::checked(WinHttpConnect(
            session.0,
            host.as_ptr(),
            u.port().unwrap_or(443),
            0,
        ))?;
        let req = Http::checked(WinHttpOpenRequest(
            conn.0,
            w!("GET"),
            path.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let disabled = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
        ok(WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&disabled as *const u32).cast(),
            4,
        ))?;
        ok(WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0))?;
        ok(WinHttpReceiveResponse(req.0, null_mut()))?;
        let mut code = 0u32;
        let mut len = 4;
        ok(WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut code as *mut u32).cast(),
            &mut len,
            null_mut(),
        ))?;
        if code != 200 {
            return Err(format!("Image download failed (HTTP {code})."));
        }
        let mut out = Vec::new();
        let mut chunk = [0u8; 32 * 1024];
        loop {
            let mut n = 0;
            ok(WinHttpReadData(
                req.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut n,
            ))?;
            if n == 0 {
                break;
            }
            if out.len() + n as usize > 60 * 1024 * 1024 {
                return Err("The image exceeds 60 MiB.".into());
            }
            out.extend_from_slice(&chunk[..n as usize]);
        }
        Ok(out)
    }
}
pub fn from_url(url: &str) -> Result<(PathBuf, Arc<Media>), String> {
    use std::io::Write;
    let data = download(url)?;
    let media = Media::from_bytes(&data)?;
    let ext = image::guess_format(&data)
        .map_err(|_| "Use a direct link to an image file.")?
        .extensions_str()[0];
    let dir = storage().join("Downloads");
    fs::create_dir_all(&dir).map_err(|_| "Could not open the image library.")?;
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = dir.join(format!("Kraken-{time}.{ext}"));
    fs::File::create_new(&path)
        .and_then(|mut f| f.write_all(&data))
        .map_err(|_| "Could not save the image to the library.")?;
    Ok((path, Arc::new(media)))
}
