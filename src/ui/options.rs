use super::*;
use crate::project::{Layout, Metric, StockFace};

fn style(s: &Editor) -> El {
    let st = &s.page().style;
    let mut colors = bar()
        .gap(16.)
        .child(swatch("Text", st.text, |s, v| s.current().style.text = v))
        .child(swatch("Background", st.background, |s, v| {
            s.current().style.background = v
        }));
    if st.gradient {
        colors = colors.child(swatch("End color", st.bottom, |s, v| {
            s.current().style.bottom = v
        }));
    }
    if let Some(rgb) = st.outline {
        colors = colors.child(swatch("Outline", rgb, |s, v| {
            s.current().style.outline = Some(v)
        }));
    }
    let toggles = bar()
        .justify_between()
        .child(toggle("Gradient", st.gradient, |s| {
            s.edit(|p| p.style.gradient = !p.style.gradient)
        }))
        .child(toggle("Outline", st.outline.is_some(), |s| {
            s.edit(|p| {
                p.style.outline = if p.style.outline.is_some() {
                    None
                } else {
                    Some(0x000000)
                }
            })
        }))
        .child(toggle("Ring", st.rings, |s| {
            s.edit(|p| p.style.rings = !p.style.rings)
        }))
        .child(toggle("NZXT", st.logo, |s| {
            s.edit(|p| p.style.logo = !p.style.logo)
        }));
    col().gap(10.).child(line()).child(colors).child(toggles)
}
fn info(s: &Editor) -> El {
    let p = s.page();
    let mut layout = bar().gap(5.);
    for (name, choice) in [
        ("Single", Layout::Single),
        ("Side by side", Layout::Columns),
        ("Stacked", Layout::Rows),
        ("Triple", Layout::Triple),
    ] {
        layout = layout.child(
            option(name, p.layout == choice, move |s| {
                s.edit(|p| p.layout = choice)
            })
            .grow(1.),
        );
    }
    let mut list = col().gap(6.);
    for (i, &m) in p.metrics().iter().enumerate() {
        let name = m.label();
        let control = tap(
            bar()
                .grow(1.)
                .px(12.)
                .h(35.)
                .radius(7.)
                .fill(c(TILE))
                .hover(c(LINE))
                .child(txt(format!("0{}", i + 1), 12., 650., p.style.colors[i]))
                .child(label(name))
                .child(spacer())
                .child(txt("›", 20., 500., MUTED)),
            "readout",
            name,
            move |s| s.panel = Panel::Metric(i),
        );
        list = list.child(
            bar()
                .key(format!("stat-{i}"))
                .gap(16.)
                .child(control)
                .child(
                    swatch("Accent", p.style.colors[i], move |s, v| {
                        s.current().style.colors[i] = v
                    })
                    .w(94.),
                ),
        );
    }
    col()
        .grow(1.)
        .gap(10.)
        .child(
            bar()
                .h(26.)
                .child(label("Layout"))
                .child(spacer())
                .child(link(
                    if p.fahrenheit {
                        "Units: °F"
                    } else {
                        "Units: °C"
                    },
                    |s| s.edit(|p| p.fahrenheit = !p.fahrenheit),
                )),
        )
        .child(layout)
        .child(cap("Data sources"))
        .child(list)
        .child(spacer())
        .child(style(s))
}
fn stock(s: &Editor) -> El {
    let p = s.page();
    let face = p.stock.face;
    let mut choices = bar().gap(5.);
    for (title, preset) in [
        ("Radial Fill", StockFace::Radial),
        ("Full Fill", StockFace::Full),
        ("Dual", StockFace::Dual),
        ("Liquid", StockFace::Liquid),
    ] {
        choices = choices.child(
            option(title, face == preset, move |s| {
                s.edit(|p| p.stock.face = preset)
            })
            .grow(1.),
        );
    }
    let mut panel = col()
        .grow(1.)
        .gap(12.)
        .child(
            bar()
                .child(label("Kraken Z presets"))
                .child(spacer())
                .child(link(
                    if p.stock.fahrenheit {
                        "Units: °F"
                    } else {
                        "Units: °C"
                    },
                    |s| s.edit(|p| p.stock.fahrenheit = !p.stock.fahrenheit),
                )),
        )
        .child(choices);
    if face == StockFace::Liquid {
        return panel
            .child(label("Liquid temperature"))
            .child(cap("White ring and coolant temperature, like the built-in display. This preset does not reset the cooler.").wrap());
    }

    panel = panel.child(cap("Data sources"));
    for (i, metric) in p.metrics().iter().enumerate() {
        panel = panel.child(
            bar()
                .child(label(if face != StockFace::Dual {
                    "Center"
                } else if i == 0 {
                    "Left"
                } else {
                    "Right"
                }))
                .child(spacer())
                .child(button(metric.label(), move |s| s.panel = Panel::Metric(i)).w(225.)),
        );
    }
    panel
        .child(line())
        .child(
            bar()
                .gap(20.)
                .child(swatch("Left color", p.stock.colors[0], |s, v| s.current().stock.colors[0] = v))
                .child(swatch("Right color", p.stock.colors[1], |s, v| s.current().stock.colors[1] = v))
                .child(spacer())
                .child(link("Reset colors", |s| {
                    s.edit(|p| p.stock.colors = crate::project::Stock::default().colors)
                })),
        )
        .child(spacer())
        .child(cap("A dash means no reading is available. For a live preview without extra software, choose CPU load or RAM usage.").wrap())
}

fn clock(s: &Editor) -> El {
    let p = s.page();
    let mut options = col().grow(1.).gap(15.).child(label("Clock face")).child(
        bar()
            .child(option("Digital", !p.analog, |s| s.edit(|p| p.analog = false)).grow(1.))
            .child(option("Analog", p.analog, |s| s.edit(|p| p.analog = true)).grow(1.)),
    );
    let mut colors = bar()
        .gap(22.)
        .child(swatch("Accent", p.style.colors[0], |s, v| {
            s.current().style.colors[0] = v
        }));
    if !p.analog {
        options = options.child(
            bar()
                .child(label("Time format"))
                .child(spacer())
                .child(option("12-hour", p.hour12, |s| s.edit(|p| p.hour12 = true)).w(86.))
                .child(option("24-hour", !p.hour12, |s| s.edit(|p| p.hour12 = false)).w(86.)),
        );
    } else {
        colors = colors.child(swatch("Second hand", p.style.colors[1], |s, v| {
            s.current().style.colors[1] = v
        }));
    }
    options
        .child(
            bar()
                .gap(25.)
                .child(toggle("Date", p.show_date, |s| {
                    s.edit(|p| p.show_date = !p.show_date)
                }))
                .child(toggle("Seconds", p.show_seconds, |s| {
                    s.edit(|p| p.show_seconds = !p.show_seconds)
                })),
        )
        .child(colors)
        .child(spacer())
        .child(style(s))
}
fn speed(s: &Editor) -> El {
    let v = s.page().speed;
    bar()
        .child(label("Speed"))
        .child(spacer())
        .child(slider("Speed", 1..=5, v.into(), 176., |s, v| {
            s.edit(|p| p.speed = v as u8)
        }))
        .child(
            txt(format!("{v} / 5"), 13., 600., MINT)
                .w(48.)
                .align(rune::Align::End),
        )
}
fn effects(s: &Editor) -> El {
    let p = s.page();
    let mut panel = col()
        .grow(1.)
        .gap(18.)
        .child(label("Animated effects"))
        .child(
            bar()
                .child(option("Tai Chi", !p.spectrum, |s| s.edit(|p| p.spectrum = false)).grow(1.))
                .child(
                    option("Spectrum Wave", p.spectrum, |s| {
                        s.edit(|p| p.spectrum = true)
                    })
                    .grow(1.),
                ),
        )
        .child(speed(s));
    if !p.spectrum {
        panel = panel.child(
            bar()
                .gap(22.)
                .child(swatch("Color 1", p.style.colors[0], |s, v| {
                    s.current().style.colors[0] = v
                }))
                .child(swatch("Color 2", p.style.colors[1], |s, v| {
                    s.current().style.colors[1] = v
                })),
        );
    }
    panel.child(line()).child(
        bar()
            .gap(24.)
            .child(toggle("NZXT logo", p.style.logo, |s| {
                s.edit(|p| p.style.logo = !p.style.logo)
            }))
            .child(swatch("Logo color", p.style.text, |s, v| {
                s.current().style.text = v
            })),
    )
}
fn spotify(s: &Editor) -> El {
    col()
        .grow(1.)
        .gap(14.)
        .child(label("Spotify · Now playing"))
        .child(cap("Show album art from Spotify for Windows. Kraken Lite reads the local media session only while this slide is active. No login required.").wrap())
        .child(toggle("Use Spotify cover art", s.page().spotify_on, |s| {
            s.edit(|p| p.spotify_on = !p.spotify_on)
        }))
        .child(cap("This permission is not saved in profiles.").wrap())
}

fn picture(s: &Editor) -> El {
    let p = s.page();
    let mut panel = col()
        .grow(1.)
        .gap(12.)
        .child(
            bar()
                .child(label("Image source"))
                .child(spacer())
                .child(link("Library", |s| s.panel = Panel::Library(0))),
        )
        .child(
            bar()
                .child(button("Choose file…", |s| s.dialog(Dialog::Image)).grow(1.))
                .child(
                    button("Open KLIPY externally", |s| {
                        s.note = files::open_klipy();
                    })
                    .grow(1.),
                ),
        )
        .child(bar().child(field(s)).child(button("Download", load_url)))
        .child(line());
    if let (Some(path), Some(media)) = (&p.source, &p.media) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let mut title = bar().child(label(name.as_ref()).grow(1.).truncate_middle());
        if media.animated() {
            title = title.child(cap(format!(
                "{:.1} seconds",
                media.duration_ms() as f64 / 1000.
            )));
        }
        let zoom = (p.transform.zoom * 100.).round() as i32;
        panel = panel
            .child(title)
            .child(
                bar()
                    .child(label("Zoom"))
                    .child(spacer())
                    .child(slider("Zoom", 25..=400, zoom, 230., |s, v| {
                        s.edit(|p| p.transform.zoom = v as f32 / 100.)
                    }))
                    .child(
                        txt(format!("{zoom}%"), 13., 600., MINT)
                            .w(49.)
                            .align(rune::Align::End),
                    ),
            )
            .child(
                bar()
                    .child(cap("Drag the picture in the preview to reposition it."))
                    .child(spacer())
                    .child(link("Reset", |s| {
                        s.edit(|p| p.transform = Default::default())
                    })),
            );
    } else {
        panel=panel.child(cap("Drop an image here or choose a PNG, JPEG, GIF or WebP file up to 60 MiB. Nothing is sent to the LCD until you confirm.").wrap());
    }
    panel
}
fn library(s: &Editor, offset: usize) -> El {
    let mut list = col().gap(7.).grow(1.).child(
        bar()
            .child(label("Image library"))
            .child(spacer())
            .child(link("Back", |s| s.panel = Panel::Editor)),
    );
    if s.recent.is_empty() {
        list = list.child(cap("Recently opened images will appear here."));
    }
    for (i, path) in s.recent.iter().enumerate().skip(offset).take(6) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let item = tap(
            el().h(34.)
                .px(10.)
                .grow(1.)
                .items_center()
                .radius(7.)
                .fill(c(TILE))
                .hover(c(LINE))
                .child(label(name.as_ref()).truncate_middle()),
            "image",
            name.as_ref(),
            move |s| s.file(s.recent[i].clone()),
        );
        list = list.child(bar().key(format!("recent-{i}")).child(item).child(link(
            "Remove",
            move |s| {
                s.recent.remove(i);
                s.panel = Panel::Library(offset.min(s.recent.len().saturating_sub(1) / 6 * 6));
                if let Err(e) = files::remember(&s.recent) {
                    s.note = Err(e);
                }
            },
        )));
    }
    let mut nav = bar();
    if offset > 0 {
        nav = nav.child(link("Previous", move |s| {
            s.panel = Panel::Library(offset - 6)
        }));
    }
    if offset + 6 < s.recent.len() {
        nav = nav.child(link("Next", move |s| s.panel = Panel::Library(offset + 6)));
    }
    list.child(
        nav.child(spacer())
            .child(cap("Removing an item keeps its file.")),
    )
}
fn metrics(s: &Editor, i: usize) -> El {
    let mut list = col().grow(1.).gap(10.).child(
        bar()
            .child(label(format!("Metric {}", i + 1)))
            .child(spacer())
            .child(link("Back", |s| s.panel = Panel::Editor)),
    );
    for pair in Metric::ALL.chunks(2) {
        let mut r = bar();
        for &m in pair {
            r = r.child(
                option(m.label(), s.page().metrics()[i] == m, move |s| {
                    s.edit(|p| {
                        if p.mode == Mode::Stock {
                            p.stock.metrics[i] = m;
                        } else {
                            p.metrics[i] = m;
                        }
                    })
                })
                .grow(1.),
            );
        }
        list = list.child(r);
    }
    let hint = cap(if cfg!(feature = "experimental-nvml") {
        "CPU temperature requires HWiNFO64 shared memory. GPU metrics use the NVIDIA driver."
    } else {
        "CPU temperature requires HWiNFO64 shared memory. GPU readings are disabled in this build."
    })
    .wrap();
    if s.page().mode == Mode::Stock {
        return list.child(hint);
    }
    let style = &s.page().style;
    let mut colors = bar().child(toggle(
        "Ring gradient",
        style.ring_end[i].is_some(),
        move |s| {
            s.current().style.ring_end[i] = if s.page().style.ring_end[i].is_some() {
                None
            } else {
                Some(s.page().style.colors[(i + 1) % 3])
            };
            s.playing = false;
            s.preview();
        },
    ));
    if let Some(end) = style.ring_end[i] {
        colors = colors
            .child(spacer())
            .child(swatch("End color", end, move |s, v| {
                s.current().style.ring_end[i] = Some(v)
            }));
    }
    list.child(colors).child(hint)
}
fn slides(s: &Editor) -> El {
    let mut panel = col().gap(10.).child(
        bar()
            .child(label("Carousel"))
            .child(spacer())
            .child(link("Done", |s| s.panel = Panel::Editor)),
    );
    for (i, p) in s.project.pages.iter().enumerate() {
        let mut r = bar()
            .key(format!("slide-{i}"))
            .child(
                option(
                    &format!("{}. {}", i + 1, p.mode.label()),
                    s.index == i,
                    move |s| s.select(i),
                )
                .w(128.),
            )
            .child(slider(
                "Duration",
                1..=120,
                p.seconds.into(),
                116.,
                move |s, v| {
                    s.project.pages[i].seconds = v as u8;
                    s.preview();
                },
            ))
            .child(cap(format!("{} s", p.seconds)).w(37.));
        if i > 0 {
            r = r.child(link("Up", move |s| {
                s.project.pages.swap(i, i - 1);
                s.select(i - 1);
                s.panel = Panel::Slides;
            }));
        }
        if s.project.pages.len() > 1 {
            r = r.child(link("Remove", move |s| {
                s.index = i;
                s.remove();
                s.panel = Panel::Slides;
            }));
        }
        panel = panel.child(r);
    }
    panel.child(line()).child(cap("Select a slide to edit it. Applying the carousel loops through the slides using the durations above.").wrap())
        .child(bar().child(if s.project.pages.len()<MAX_PAGES {button("+ Add slide",Editor::add)}else{spacer()})
            .child(if s.project.pages.len()>1 {button(if s.playing {"Stop preview"}else{"Play"},|s|{s.playing=!s.playing;s.preview();})}else{spacer()}))
}
fn startup_settings(s: &Editor) -> El {
    let mut panel = col().grow(1.).gap(14.).child(
        bar()
            .child(label("Auto apply on startup"))
            .child(spacer())
            .child(link("Back", |s| s.panel = Panel::Editor)),
    );
    panel = match &s.startup {
        startup::Status::Off => panel.child(cap("Off. No automatic transfer is scheduled.").wrap()),
        startup::Status::On => panel.child(cap("At Windows sign-in, Kraken Lite sends the saved image or GIF once, then exits.").wrap()),
        startup::Status::Live => panel.child(cap("At Windows sign-in, Kraken Lite starts your saved live profile in the system tray. Open it from the tray to edit, stop updates or quit.").wrap()),
        startup::Status::Paused(reason) => panel
            .child(txt("Check startup settings", 14., 600., WARN))
            .child(cap(reason.as_str()).wrap().max_lines(4)),
    };
    panel = panel.child(line())
        .child(cap("Select Apply to LCD and enable Auto apply on startup. Use Send once for an image or GIF, or enable Live updates for a clock, readings, effects or a carousel.").wrap())
        .child(cap("Keep this EXE and any live carousel images in place. If startup fails or is interrupted, apply again to resume.").wrap());
    if !matches!(s.startup, startup::Status::Off) {
        panel = panel.child(button("Disable auto apply", Editor::disable_startup));
    }
    panel
}

fn confirmation(s: &Editor) -> El {
    let mut panel = col().grow(1.).justify_center().gap(12.);
    let (action, enabled) = if let Panel::Apply(delivery) = s.panel {
        let repeat = delivery.is_live();
        let mut enabled = matches!(s.preview, Some(Ok(None)));
        let target = if repeat {
            format!("All slides ({})", s.project.pages.len())
        } else {
            format!("Slide {}", s.index + 1)
        };
        panel = panel
            .child(txt("Send to Kraken Z?", 22., 650., WHITE))
            .child(label(format!(
                "{target}   ·   Brightness {}%   ·   Rotation {}°",
                s.project.brightness,
                s.project.angle as u16 * 30
            )).wrap())
            .child(toggle("Live updates", repeat, move |s| {
                s.panel = Panel::Apply(if repeat { Delivery::Once } else { Delivery::Live });
            }))
            .child(cap(if repeat {
                "Start the full profile from slide 1. The app will keep sending updates over USB until you stop them."
            } else {
                "Upload only this slide. Clocks and readings stay fixed. Animated GIFs play on the cooler."
            }).wrap());
        if repeat && s.project.needs_updates() {
            let selected = matches!(delivery, Delivery::LiveStartup { .. });
            panel = panel.child(toggle("Auto apply on startup", selected, move |s| {
                s.panel = Panel::Apply(if selected {
                    Delivery::Live
                } else {
                    Delivery::LiveStartup { spotify: false }
                });
            }));
            if let Delivery::LiveStartup { spotify } = delivery {
                panel = panel.child(cap("Replace the startup setting with this profile. Live updates will run in the system tray at sign-in. Keep carousel image files in place.").wrap());
                if s.project.uses_spotify() {
                    enabled &= spotify;
                    panel = panel.child(toggle(
                        "Allow Spotify cover art at sign-in",
                        spotify,
                        move |s| {
                            s.panel = Panel::Apply(Delivery::LiveStartup { spotify: !spotify });
                        },
                    ));
                }
            } else if matches!(s.startup, startup::Status::Live | startup::Status::On) {
                panel = panel.child(cap("The existing startup setting will not change.").wrap());
            }
        } else if repeat {
            panel = panel.child(cap("A single image or GIF plays on the LCD. Turn off Live updates to save it for sign-in.").wrap());
        } else if s.page().mode == Mode::Picture {
            let selected = delivery == Delivery::Startup;
            panel = panel.child(toggle("Auto apply on startup", selected, move |s| {
                s.panel = Panel::Apply(if selected {
                    Delivery::Once
                } else {
                    Delivery::Startup
                });
            }));
            if selected {
                panel = panel.child(cap("Save this image and LCD settings for Windows sign-in. Kraken Lite will send them once and exit. This replaces any previous startup image.").wrap());
            } else if matches!(s.startup, startup::Status::Live | startup::Status::On) {
                panel = panel.child(cap("The existing startup setting will not change.").wrap());
            }
        }
        (if repeat { "Start live" } else { "Send once" }, enabled)
    } else {
        panel = panel
            .child(txt("Restore the default display?", 22., 650., WHITE))
            .child(label("The LCD will show the built-in liquid temperature display. Pump and fan settings will not change.").wrap());
        ("Confirm", true)
    };
    panel
        .child(cap("If another app controls this LCD, close it before sending.").wrap())
        .child(
            bar()
                .child(primary(action, enabled, Editor::confirm))
                .child(button("Cancel", |s| s.panel = Panel::Editor)),
        )
}
pub(super) fn controls(s: &Editor) -> El {
    match s.panel {
        Panel::Apply(_) | Panel::Stock => return confirmation(s),
        Panel::Startup => return startup_settings(s),
        Panel::Metric(i) => return metrics(s, i),
        Panel::Library(offset) => return library(s, offset),
        Panel::Slides => return slides(s),
        Panel::Editor => (),
    }
    let mut tabs = bar().gap(4.).key("modes");
    for mode in Mode::ALL {
        let active = s.page().mode == mode;
        let node = el()
            .grow(match mode {
                Mode::Picture | Mode::Stock => 1.25,
                Mode::Clock => 0.8,
                _ => 1.,
            })
            .h(36.)
            .radius(8.)
            .center()
            .fill(c(if active { 0x2b3741 } else { SURFACE }))
            .hover(c(0x27313c))
            .child(txt(
                mode.label(),
                13.,
                600.,
                if active { MINT } else { MUTED },
            ));
        tabs = tabs.child(
            tap(node, mode.label(), mode.label(), move |s| {
                s.choose_mode(mode)
            })
            .role("tab")
            .checked(active),
        );
    }
    let body = match s.page().mode {
        Mode::Info => info(s),
        Mode::Clock => clock(s),
        Mode::Effects => effects(s),
        Mode::Picture => picture(s),
        Mode::Spotify => spotify(s),
        Mode::Stock => stock(s),
    };
    let mut pages = bar()
        .gap(6.)
        .child(link("Carousel", |s| s.panel = Panel::Slides));
    for i in 0..s.project.pages.len() {
        pages = pages.child(
            option(
                &(i + 1).to_string(),
                if s.playing {
                    s.shown == i
                } else {
                    s.index == i
                },
                move |s| s.select(i),
            )
            .w(31.),
        );
    }
    if s.project.pages.len() < MAX_PAGES {
        pages = pages.child(link("+ Add", Editor::add));
    }
    pages = pages.child(spacer());
    if s.project.pages.len() > 1 {
        pages = pages.child(link(if s.playing { "Stop" } else { "Play" }, |s| {
            s.playing = !s.playing;
            s.preview();
        }));
    }
    col()
        .grow(1.)
        .gap(15.)
        .child(tabs)
        .child(body)
        .child(line())
        .child(pages)
}
