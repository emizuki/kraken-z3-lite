mod options;
mod widgets;
use super::{Command, Delivery, Dialog, Editor, Event, MAX_PAGES, Mode, Panel, files, startup};
use rune::{Color, Cursor, Cx, El, Shape, TextStyle, col, el, row, text};
use widgets::*;

fn load_url(s: &mut Editor) {
    let link = s.image_url.text.trim().to_owned();
    s.job("Downloading image…", move || {
        Event::Media(files::from_url(&link))
    });
}
fn header(s: &Editor) -> El {
    let mark = Shape::new()
        .stroke([[6., 5.], [6., 23.]], 3., c(MINT))
        .stroke([[21., 5.], [12., 14.], [21., 23.]], 3., c(MINT));
    let (status, color) = if !crate::LCD_ENABLED {
        ("Preview only", WARN)
    } else if s.live {
        ("Live", MINT)
    } else if s.connected {
        ("Connected", MINT)
    } else if s.busy {
        ("Scanning", MUTED)
    } else {
        ("Offline", WARN)
    };
    let mut head = bar()
        .h(66.)
        .px(23.)
        .gap(12.)
        .child(el().size(29., 29.).shape(mark))
        .child(txt("Kraken Lite", 20., 700., WHITE))
        .child(el().size(1., 19.).fill(c(LINE)))
        .child(txt("Kraken Z · 320 × 320", 13., 500., MUTED))
        .child(spacer())
        .child(el().size(7., 7.).radius(4.).fill(c(color)))
        .child(txt(status, 13., 500., color));
    if crate::LCD_ENABLED {
        head = head.child(link(
            match s.startup {
                startup::Status::Off => "Startup: Off",
                startup::Status::On => "Startup: On",
                startup::Status::Live => "Startup: Live",
                startup::Status::Paused(_) => "Startup: Paused",
            },
            |s| {
                if s.session.is_none() {
                    s.startup = startup::status();
                }
                s.panel = Panel::Startup;
            },
        ));
    }
    if crate::LCD_ENABLED && !s.live {
        head = head.child(link(if s.connected { "Rescan" } else { "Connect" }, |s| {
            s.busy = true;
            s.note = Ok("Scanning for devices…".into());
            s.send(Command::Scan);
        }));
    }
    head.child(button("Open profile", |s| s.dialog(Dialog::Load)))
        .child(button("Save profile", |s| s.dialog(Dialog::Save)))
}
fn lcd(s: &Editor) -> El {
    let brightness = s.project.brightness;
    let p = &s.project.pages[if s.playing {
        s.shown.min(s.project.pages.len() - 1)
    } else {
        s.index
    }];
    let mut display = el()
        .size(320., 320.)
        .radius(160.)
        .clip_rounded(160.)
        .fill(c(0x040609))
        .center();
    match &s.preview {
        None => display = display.child(cap("Rendering…")),
        Some(Err(e)) => {
            display = display.child(
                txt(e.as_str(), 14., 500., MUTED)
                    .w(235.)
                    .align(rune::Align::Center)
                    .wrap()
                    .max_lines(6),
            )
        }
        Some(Ok(_)) => {
            display = display.pixels(&s.pixels);
            if brightness != 100 {
                display = display.child(
                    el().size(320., 320.)
                        .radius(160.)
                        .fill(c(0).alpha(1. - (brightness as f32 / 100.).sqrt())),
                );
            }
        }
    }
    if p.mode == Mode::Picture && p.media.is_some() && !s.playing {
        display =
            display
                .key("drag-picture")
                .cursor(Cursor::Grab)
                .on_drag(|s: &mut Editor, d, tx| {
                    if d.phase == rune::Phase::Down {
                        let t = s.page().transform;
                        d.data_xy = [t.x, t.y];
                    }
                    let angle = s.preview_angle();
                    let (x, y) = if d.cancelled() {
                        (0., 0.)
                    } else {
                        (d.dx, d.dy)
                    };
                    s.current().move_image(d.data_xy, x, y, angle);
                    s.panel = Panel::Editor;
                    s.refresh();
                    tx.instant();
                });
    }
    let rim = el()
        .size(344., 344.)
        .center()
        .radius(172.)
        .border(1., c(0x343d48))
        .fill(c(0x1b2129))
        .child(
            el().size(334., 334.)
                .radius(167.)
                .center()
                .fill(c(0x050608))
                .child(display),
        );
    let mut desc = bar()
        .w(342.)
        .h(30.)
        .child(cap(if s.playing {
            format!("Preview · Slide {}", s.shown + 1)
        } else {
            "Preview".into()
        }))
        .child(spacer());
    if s.mount.is_some_and(|a| a != 0) && !s.playing {
        desc = desc
            .child(toggle("As mounted", s.compensate, |s| {
                s.compensate = !s.compensate;
                s.changed();
            }))
            .child(spacer());
    }
    if matches!(s.preview, Some(Ok(_))) {
        desc = desc.child(link("Export PNG", |s| s.dialog(Dialog::Png)));
    }
    let settings = col()
        .w(346.)
        .gap(6.)
        .child(
            bar()
                .child(label("Brightness"))
                .child(spacer())
                .child(slider(
                    "Brightness",
                    0..=100,
                    brightness.into(),
                    204.,
                    |s, v| {
                        s.project.brightness = v as u8;
                        s.panel = Panel::Editor;
                    },
                ))
                .child(
                    txt(format!("{brightness}%"), 14., 600., WHITE)
                        .w(48.)
                        .align(rune::Align::End),
                ),
        )
        .child(
            bar()
                .child(label("Rotation"))
                .child(spacer())
                .child(button("−30°", |s| s.rotate(11)))
                .child(
                    txt(format!("{}°", s.project.angle as u16 * 30), 14., 600., MINT)
                        .w(68.)
                        .align(rune::Align::Center),
                )
                .child(button("+30°", |s| s.rotate(1))),
        );
    col()
        .w(394.)
        .items_center()
        .justify_center()
        .gap(11.)
        .child(desc)
        .child(rim)
        .child(settings)
}
fn footer(s: &Editor) -> El {
    let (msg, color) = match &s.note {
        Err(msg) => (msg.as_str(), WARN),
        Ok(msg) if !msg.is_empty() => (msg.as_str(), MUTED),
        _ => match &s.preview {
            Some(Ok(Some(msg))) => (*msg, WARN),
            _ if s.live => (
                "The LCD is using the last applied profile. Apply again to update it.",
                MUTED,
            ),
            _ if !crate::LCD_ENABLED => (
                "USB access is disabled. You can still edit profiles and export PNGs.",
                MUTED,
            ),
            _ if !s.connected => ("Select Connect to use the Kraken Z LCD.", MUTED),
            _ => (
                "Editing the preview. Use Apply to LCD to send changes.",
                MUTED,
            ),
        },
    };
    let mut foot = bar().h(70.).px(24.).gap(12.).child(
        txt(msg, 13., 450., color)
            .wrap()
            .max_lines(3)
            .min_w(0.)
            .grow(1.),
    );
    if crate::LCD_ENABLED && !matches!(s.panel, Panel::Apply(_) | Panel::Stock | Panel::Startup) {
        if s.live {
            foot = foot
                .child(button("Hide to tray", Editor::hide_to_tray))
                .child(button("Stop updates", Editor::stop_updates));
        }
        if s.connected {
            foot = foot.child(button("Default LCD", |s| s.panel = Panel::Stock));
        }
        foot = foot.child(primary(
            "Apply to LCD",
            s.connected && !s.busy,
            Editor::begin_apply,
        ));
    }
    foot
}
pub(super) fn view(s: &Editor, _: &mut Cx<Editor>) -> El {
    let body = row()
        .grow(1.)
        .px(12.)
        .gap(12.)
        .child(lcd(s))
        .child(
            col()
                .grow(1.)
                // The editor must shrink below the intrinsic width of an unbroken URL.
                .min_w(0.)
                .padding(20.)
                .radius(16.)
                .border(1., c(LINE))
                .fill(c(SURFACE))
                .child(options::controls(s)),
        )
        .child(el().w(0.));
    let root = col()
        .w_full()
        .h_full()
        .fill(c(BG))
        .child(header(s))
        .child(body)
        .child(el().h(14.))
        .child(line())
        .child(footer(s));
    if s.busy {
        root.inert()
    } else {
        root.on_drop_files(|s: &mut Editor, files, _| {
            if let Some(path) = files.first() {
                s.file(path.clone());
            }
        })
        .accepts_extensions(&["png", "jpg", "jpeg", "gif", "webp"])
    }
}
