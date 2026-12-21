//! All actions go through the existing editor and USB worker, even when there is no window.
use crate::Editor;
use rune::{AppHandle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

fn icon() -> Result<TrayIcon, String> {
    let pixels = |png: &[u8]| {
        image::load_from_memory_with_format(png, image::ImageFormat::Png)
            .map(|image| image.into_rgba8().into_raw())
            .map_err(|e| format!("Could not load the tray icon: {e}"))
    };
    let small = pixels(include_bytes!("../assets/tray-16.png"))?;
    let large = pixels(include_bytes!("../assets/tray-32.png"))?;
    Ok(TrayIcon::rgba(16, 16, small).with_rgba(32, 32, large))
}

fn dispatch(handle: &AppHandle<Editor>, event: TrayEvent) {
    match event {
        TrayEvent::Activate { .. } => handle.update(|s, _| s.open_editor()),
        TrayEvent::Menu(id) => match id.as_str() {
            "open" => handle.update(|s, _| s.open_editor()),
            "stop" => handle.update(|s, _| {
                s.open_editor();
                s.stop_updates();
            }),
            "quit" => handle.quit(),
            _ => (),
        },
        _ => (),
    }
}

pub fn create(handle: AppHandle<Editor>) -> Result<Tray, String> {
    let spec = TraySpec::new("KrakenLite.USB", "Kraken Lite", icon()?)
        .tooltip("Kraken Lite · Live updates")
        .menu(vec![
            TrayItem::action("open", "Open Kraken Lite"),
            TrayItem::action("stop", "Stop live updates and open"),
            TrayItem::Separator,
            TrayItem::action("quit", "Quit Kraken Lite"),
        ]);
    Tray::new(spec, move |event| dispatch(&handle, event))
        .map_err(|e| format!("Could not create the system tray icon: {e}"))
}

#[cfg(all(test, feature = "experimental-lcd"))]
mod tests {
    use super::*;

    #[test]
    fn live_window_hides_reopens_and_stops_without_connecting() {
        let app = crate::editor_app();
        let handle = app.handle();
        let mut rt = app.headless_runtime((888., 626.), rune::Env::new(true, 1.));
        rt.frame(0.);
        rt.update(|s, _| {
            s.live = true;
            s.connected = true;
            s.note =
                Ok("Live startup saved. Close the window to keep updating in the tray.".into());
            s.enable_tray().unwrap();
        });
        rt.frame(0.016);
        let elements = rt.elements();
        for key in [
            "Hide to tray",
            "Stop updates",
            "Default LCD",
            "Apply to LCD",
        ] {
            let button = elements
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap();
            let [x, y, w, h] = button.rect;
            assert!(
                x >= 0. && y >= 0. && x + w <= 888. && y + h <= 626.,
                "{key}: {:?}",
                button.rect
            );
        }
        rt.update(|s, _| s.connected = false);
        assert_eq!(rt.request_close(), rune::CloseResponse::Defer);
        assert!(rt.state.hidden && rt.state.live);
        let revision = rt.state.revision;
        dispatch(&handle, TrayEvent::Activate { token: None });
        rt.frame(0.016);
        assert!(!rt.state.hidden && rt.state.live && rt.state.revision > revision);
        rt.click("Hide to tray");
        assert!(rt.state.hidden);
        dispatch(&handle, TrayEvent::Menu("stop".into()));
        rt.frame(0.016);
        assert!(!rt.state.hidden && !rt.state.connected);
        assert!(rt.state.busy || (!rt.state.live && rt.state.tray.is_none()));
        assert_eq!(rt.request_close(), rune::CloseResponse::Close);
    }
}
