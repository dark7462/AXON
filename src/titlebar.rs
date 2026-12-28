//! Use the workspace toolbar as the Windows caption. GPUI maps the four
//! WindowControlArea values to Win32 non-client hit tests, including WM_CLOSE.
use super::*;
use component::{Icon, IconName};
use ui::{label, palette, row};

const HEIGHT: f32 = 43.;
const BUTTON_WIDTH: f32 = 46.;

pub fn windows_ui() -> bool {
    let preview = cfg!(feature = "ui-smoke") && std::env::var_os("AXON_PREVIEW_TITLEBAR").is_some();
    cfg!(windows) || preview
}

pub fn enabled(w: &Window) -> bool {
    windows_ui() && !w.is_fullscreen()
}

pub fn inset(w: &Window) -> f32 {
    if enabled(w) { HEIGHT } else { 0. }
}

pub fn toolbar_width(w: &Window) -> f32 {
    let width = f32::from(w.viewport_size().width);
    if enabled(w) {
        (width - 3. * BUTTON_WIDTH).max(0.)
    } else {
        width
    }
}

// Dialogs block workspace input while the caption stays available.
pub fn backdrop(w: &Window) -> Div {
    div().absolute().inset_0().top(px(inset(w))).occlude()
}

// A separate hit target behind the panel avoids dismissing it on child clicks.
pub fn dismiss_layer(id: &'static str) -> Stateful<Div> {
    div().id(id).absolute().inset_0().on_click(|_, w, cx| {
        cx.stop_propagation();
        w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
    })
}

// Keep interactive descendants out of the caption hit test. Without this,
// Windows treats a click on a toolbar action as a request to move the window.
pub fn button(
    cmd: &'static str,
    name: &str,
    text: &str,
    color: u32,
    cx: &Context<Axon>,
) -> Stateful<Div> {
    ui::button(cmd, name, text, color, cx).occlude()
}

fn control(
    area: WindowControlArea,
    name: &'static str,
    glyph: IconName,
    active: bool,
) -> Stateful<Div> {
    let p = palette();
    let close = area == WindowControlArea::Close;
    row()
        .id(name)
        .role(Role::Button)
        .aria_label(name)
        .flex_none()
        .w(px(BUTTON_WIDTH))
        .h_full()
        .justify_center()
        .text_color(rgb(if active { p.text } else { p.sub }))
        .hover(move |d| {
            d.bg(rgb(if close { 0xc42b1c } else { p.raised }))
                .text_color(rgb(if close { 0xffffff } else { p.text }))
        })
        .active(move |d| d.bg(rgb(if close { 0xa52518 } else { p.selected })))
        .tooltip(move |w, cx| component::tooltip::Tooltip::new(name).build(w, cx))
        .window_control_area(area)
        .child(Icon::new(glyph).size(px(16.)))
}

pub fn frame(toolbar: Div, zen: bool, blocked: bool, w: &Window, cx: &Context<Axon>) -> Div {
    let p = palette();
    let active = w.is_window_active();
    let (name, glyph) = if w.is_maximized() {
        ("Restore", IconName::WindowRestore)
    } else {
        ("Maximize", IconName::WindowMaximize)
    };
    let width = toolbar_width(w);
    let bar = if zen || width < 490. {
        row()
            .px_3()
            .gap_2()
            .when(!zen, |d| {
                d.child(button("Commands", "menu", "", p.text, cx))
            })
            .when(width > 200., |d| {
                d.child(
                    label("AXON", p.sub)
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD),
                )
            })
            .child(div().flex_1())
            .when(zen, |d| {
                d.child(button(
                    "Zen",
                    "minimize",
                    if width > 220. { "Exit Zen" } else { "" },
                    p.sub,
                    cx,
                ))
            })
    } else {
        toolbar
    };
    row()
        .h(px(HEIGHT))
        .flex_none()
        .gap_0()
        .child(
            bar.flex_1()
                .min_w_0()
                .h_full()
                .relative()
                .overflow_hidden()
                .window_control_area(WindowControlArea::Drag)
                .when(blocked, |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .occlude()
                            .bg(rgba((p.bg << 8) | 0x90))
                            .window_control_area(WindowControlArea::Drag),
                    )
                }),
        )
        .child(control(
            WindowControlArea::Min,
            "Minimize",
            IconName::WindowMinimize,
            active,
        ))
        .child(control(WindowControlArea::Max, name, glyph, active))
        .child(control(
            WindowControlArea::Close,
            "Close",
            IconName::WindowClose,
            active,
        ))
}
