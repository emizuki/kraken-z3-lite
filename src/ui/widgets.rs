use super::*;
use rune::{Key, Phase};

pub(super) const BG: u32 = 0x0c1015;
pub(super) const SURFACE: u32 = 0x151a22;
pub(super) const TILE: u32 = 0x202731;
pub(super) const LINE: u32 = 0x2c343f;
pub(super) const WHITE: u32 = 0xf2f6f8;
pub(super) const MUTED: u32 = 0xa3afbf;
pub(super) const MINT: u32 = 0x72e3c4;
pub(super) const DARK_MINT: u32 = 0x193c37;
pub(super) const WARN: u32 = 0xffbd82;

pub(super) fn c(rgb: u32) -> Color {
    Color::srgb(rgb)
}
pub(super) fn txt(s: impl rune::IntoTextStr, size: f32, weight: f32, rgb: u32) -> El {
    text(s).font(TextStyle::new(size, weight)).color(c(rgb))
}
pub(super) fn cap(s: impl rune::IntoTextStr) -> El {
    txt(s, 12., 500., MUTED)
}
pub(super) fn label(s: impl rune::IntoTextStr) -> El {
    txt(s, 14., 550., WHITE)
}
pub(super) fn line() -> El {
    el().h(1.).fill(c(LINE))
}
pub(super) fn spacer() -> El {
    el().grow(1.)
}
pub(super) fn bar() -> El {
    row().items_center().gap(8.)
}

pub(super) fn tap(node: El, key: &str, name: &str, act: impl Fn(&mut Editor) + 'static) -> El {
    node.key(key)
        .role("button")
        .label(name)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut Editor| act(s))
}
pub(super) fn button(name: &str, act: impl Fn(&mut Editor) + 'static) -> El {
    tap(
        el().center()
            .h(34.)
            .px(13.)
            .radius(8.)
            .fill(c(TILE))
            .border(1., c(LINE))
            .hover(c(0x303b48))
            .press(c(0x374655))
            .child(txt(name, 13., 550., WHITE)),
        name,
        name,
        act,
    )
}
pub(super) fn primary(name: &str, active: bool, act: impl Fn(&mut Editor) + 'static) -> El {
    let node = el()
        .center()
        .h(40.)
        .px(21.)
        .radius(9.)
        .fill(c(if active { MINT } else { LINE }))
        .child(txt(name, 14., 650., if active { 0x092d25 } else { MUTED }));
    if active {
        tap(node.hover(c(0x9beed6)).press(c(0x57c9aa)), name, name, act)
    } else {
        node.disabled(true)
    }
}
pub(super) fn link(name: &str, act: impl Fn(&mut Editor) + 'static) -> El {
    tap(
        el().h(30.)
            .center()
            .px(7.)
            .radius(6.)
            .hover(c(TILE))
            .child(txt(name, 13., 550., MINT)),
        name,
        name,
        act,
    )
}
pub(super) fn option(name: &str, on: bool, act: impl Fn(&mut Editor) + 'static) -> El {
    tap(
        el().center()
            .h(32.)
            .radius(7.)
            .fill(c(if on { DARK_MINT } else { TILE }))
            .hover(c(if on { 0x235149 } else { 0x2c3540 }))
            .border(1., c(if on { 0x347265 } else { LINE }))
            .child(txt(name, 13., 600., if on { MINT } else { MUTED })),
        name,
        name,
        act,
    )
    .role("radio")
    .checked(on)
}
pub(super) fn toggle(name: &str, on: bool, act: impl Fn(&mut Editor) + 'static) -> El {
    let track = el()
        .size(32., 18.)
        .radius(9.)
        .fill(c(if on { MINT } else { 0x424d5e }))
        .child(
            el().size(12., 12.)
                .absolute(if on { 17. } else { 3. }, 3.)
                .radius(6.)
                .fill(c(if on { 0x0a3c32 } else { WHITE })),
        );
    tap(
        bar().h(26.).child(track).child(txt(name, 13., 500., WHITE)),
        name,
        name,
        act,
    )
    .role("switch")
    .checked(on)
}

pub(super) fn slider(
    name: &'static str,
    range: std::ops::RangeInclusive<i32>,
    value: i32,
    width: f32,
    change: impl Fn(&mut Editor, i32) + Copy + 'static,
) -> El {
    let (lo, hi) = (*range.start(), *range.end());
    let x = (width - 16.) * (value - lo) as f32 / (hi - lo) as f32;
    el().key(name)
        .role("slider")
        .label(name)
        .range_value(value as f64, lo as f64, hi as f64)
        .cursor(Cursor::Pointer)
        .focusable(true)
        .size(width, 28.)
        .child(
            el().absolute(6., 12.)
                .size(width - 12., 4.)
                .radius(2.)
                .fill(c(0x3a4755)),
        )
        .child(
            el().absolute(6., 12.)
                .size(x + 2., 4.)
                .radius(2.)
                .fill(c(MINT)),
        )
        .child(
            el().absolute(x, 6.)
                .size(16., 16.)
                .radius(8.)
                .fill(c(WHITE))
                .border(2., c(MINT)),
        )
        .on_drag(move |s: &mut Editor, d, _| {
            if d.phase == Phase::Down {
                d.data = value as f32;
            }
            let next = if d.cancelled() {
                d.data as i32
            } else {
                lo + (((d.x - 8.) / (d.w - 16.)).clamp(0., 1.) * (hi - lo) as f32).round() as i32
            };
            if next != value {
                change(s, next);
            }
        })
        .on_key(move |s: &mut Editor, k, _| {
            let v = match k.key {
                Key::Left | Key::Down => value - 1,
                Key::Right | Key::Up => value + 1,
                Key::Home => lo,
                Key::End => hi,
                _ => return false,
            };
            change(s, v.clamp(lo, hi));
            true
        })
}
pub(super) fn swatch(name: &str, rgb: u32, set: impl Fn(&mut Editor, u32) + 'static) -> El {
    tap(
        bar()
            .gap(6.)
            .h(29.)
            .radius(6.)
            .hover(c(TILE))
            .child(
                el().size(21., 21.)
                    .radius(7.)
                    .fill(c(rgb))
                    .border(1., c(WHITE).alpha(0.28)),
            )
            .child(txt(name, 13., 500., WHITE)),
        name,
        name,
        move |s| {
            if let Some(chosen) = files::choose_color(rgb) {
                set(s, chosen);
                s.changed();
            }
        },
    )
}
pub(super) fn field(s: &Editor) -> El {
    let placeholder = "Direct HTTPS image or GIF URL";
    rune::text_input(&s.image_url, TextStyle::new(13., 400.))
        .key("image-url")
        .label(placeholder)
        .grow(1.)
        .min_w(0.)
        .single_line()
        .h(36.)
        .px(10.)
        .align_y(rune::Align::Center)
        .fill(c(BG))
        .border(1., c(LINE))
        .radius(7.)
        .color(c(WHITE))
        .placeholder(placeholder, c(MUTED))
        .on_edit(|s: &mut Editor| &mut s.image_url)
        .on_submit(|s: &mut Editor, _| super::load_url(s))
}
