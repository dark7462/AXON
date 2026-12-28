//! Native viewer for notebook rasters. Only optional, bounded numeric metadata is used.
use super::*;
use ui::*;

#[derive(Clone, serde::Deserialize)]
struct Axis {
    bounds: [f64; 8],
    log: [bool; 2],
    labels: [String; 2],
}
impl Axis {
    fn at(&self, x: f64, y: f64) -> Option<[f64; 2]> {
        let [left, bottom, right, top, x0, x1, y0, y1] = self.bounds;
        if right <= left || top <= bottom || x < left || y < bottom || x > right || y > top {
            return None;
        }
        let interp = |a: f64, b: f64, t: f64, log: bool| {
            if log {
                (a.ln() * (1. - t) + b.ln() * t).exp()
            } else {
                a * (1. - t) + b * t
            }
        };
        let pair = [
            interp(x0, x1, (x - left) / (right - left), self.log[0]),
            interp(y0, y1, (y - bottom) / (top - bottom), self.log[1]),
        ];
        pair.iter().all(|v| v.is_finite()).then_some(pair)
    }
}
fn number(value: f64) -> String {
    if value != 0. && !(0.001..1e6).contains(&value.abs()) {
        format!("{value:.3e}")
    } else {
        format!("{value:.4}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}
pub struct Viewer {
    gallery: Vec<(usize, usize, Cell)>,
    index: usize,
    image: Arc<Image>,
    axes: Vec<Axis>,
    ext: &'static str,
    width: f32,
    height: f32,
    zoom: f32,
    offset: [f32; 2],
    pointer: Option<[f32; 2]>,
    note: String,
}
impl Viewer {
    fn select(&mut self, index: usize) {
        let (_, j, cell) = &self.gallery[index];
        let output = &cell.outputs()[*j];
        let Some((image, ext)) = raster(output) else {
            self.note = "Unsupported or oversized image".into();
            return;
        };
        let Ok(dim) = imagesize::blob_size(&image.bytes) else {
            return;
        };
        self.width = dim.width.max(1) as f32;
        self.height = dim.height.max(1) as f32;
        self.axes = output["metadata"]["image/png"]["axon_axes"]
            .as_array()
            .into_iter()
            .flatten()
            .take(32)
            .filter_map(|v| serde_json::from_value::<Axis>(v.clone()).ok())
            .filter(|a| a.labels.iter().all(|l| l.len() <= 192))
            .collect();
        self.index = index;
        self.image = image;
        self.ext = ext;
        self.fit();
    }
    fn fit(&mut self) {
        self.offset = [0., 0.];
        self.zoom = 1.;
        self.pointer = None;
        self.note.clear()
    }
    fn scale(&mut self, factor: f32) {
        let previous = self.zoom;
        self.zoom = (previous * factor).clamp(1., 8.);
        for off in &mut self.offset {
            *off *= self.zoom / previous;
        }
        if self.zoom == 1. {
            self.fit()
        }
    }
    #[cfg(feature = "ui-smoke")]
    pub fn verify_coordinates(&self) {
        let a = &self.axes[0];
        let [left, bottom, right, top, ..] = a.bounds;
        let label = self.position(
            ((left + right) / 2.) as f32,
            self.height - ((bottom + top) / 2.) as f32,
        );
        assert!(
            label.contains("train step") && label.contains("15000") && label.contains("loss"),
            "{label}"
        );
    }
    fn position(&self, x: f32, y: f32) -> String {
        for axis in self.axes.iter().rev() {
            if let Some([a, b]) = axis.at(x.into(), (self.height - y).into()) {
                return format!(
                    "{}   {}     ·     {}   {}",
                    axis.labels[0],
                    number(a),
                    axis.labels[1],
                    number(b)
                );
            }
        }
        format!("{} × {} px", self.width, self.height)
    }
}
// Pointer movement in the viewer should not repeatedly decode visible notebook outputs.
// Weak document references also invalidate cached rasters on display_id updates.
struct Cached {
    cell: std::sync::Weak<V>,
    index: usize,
    image: Arc<Image>,
    ext: &'static str,
}
#[derive(Default)]
pub struct RasterCache(std::collections::VecDeque<Cached>);
impl RasterCache {
    pub fn get(&mut self, c: &Cell, index: usize) -> Option<(Arc<Image>, &'static str)> {
        let data = &c.outputs()[index]["data"];
        if data.get("image/png").is_none() && data.get("image/jpeg").is_none() {
            return None;
        }
        self.0.retain(|item| item.cell.strong_count() > 0);
        let cell = Arc::downgrade(&c.data);
        if let Some(hit) = self
            .0
            .iter()
            .find(|e| e.cell.ptr_eq(&cell) && e.index == index)
        {
            return Some((hit.image.clone(), hit.ext));
        }
        let (image, ext) = raster(&c.outputs()[index])?;
        let mut size =
            self.0.iter().map(|e| e.image.bytes.len()).sum::<usize>() + image.bytes.len();
        while !self.0.is_empty() && (size > 32 * 1024 * 1024 || self.0.len() >= 16) {
            size -= self.0.pop_front().unwrap().image.bytes.len();
        }
        self.0.push_back(Cached {
            cell,
            index,
            image: image.clone(),
            ext,
        });
        Some((image, ext))
    }
}
fn raster(output: &V) -> Option<(Arc<Image>, &'static str)> {
    for (mime, format, ext) in [
        ("image/png", ImageFormat::Png, "png"),
        ("image/jpeg", ImageFormat::Jpeg, "jpeg"),
    ] {
        if let Some(raw) = output["data"].get(mime)
            && let Some(image) = rich::decode_raster(&lines(raw), format)
        {
            return Some((image, ext));
        }
    }
    None
}
impl Axon {
    pub fn open_plot(
        &mut self,
        cell: usize,
        output: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut gallery = Vec::new();
        for (i, c) in self.tab().book.cells.iter().enumerate() {
            for (j, o) in c.outputs().iter().enumerate() {
                if o["data"].get("image/png").is_some() || o["data"].get("image/jpeg").is_some() {
                    gallery.push((i, j, c.clone()))
                }
            }
        }
        if gallery.is_empty() {
            self.prompt(
                "Plot actions",
                vec![
                    "Open plotting example".into(),
                    "Plot style".into(),
                    "Python environment".into(),
                ],
                "",
                w,
                cx,
            );
            return;
        }
        let index = gallery
            .iter()
            .position(|(i, j, _)| *i == cell && *j == output)
            .unwrap_or(0);
        let mut v = Viewer {
            gallery,
            index,
            image: Arc::new(Image::from_bytes(ImageFormat::Png, vec![])),
            ext: "png",
            width: 0.,
            height: 0.,
            axes: vec![],
            zoom: 1.,
            offset: [0., 0.],
            pointer: None,
            note: String::new(),
        };
        v.select(index);
        if v.width == 0. {
            self.message = v.note;
            return;
        }
        self.viewer = Some(v);
        self.focus.focus(w, cx);
        cx.notify();
    }
    pub fn save_plot(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(v) = &mut self.viewer else { return };
        let mut path = self.dir.join(name);
        if path.extension().is_none() {
            path.set_extension(v.ext);
        }
        if path.extension().and_then(|s| s.to_str()) != Some(v.ext) {
            v.note = format!("Use a .{} filename", v.ext)
        } else {
            v.note = match axon_notebook::create_new(&path, &v.image.bytes) {
                Ok(_) => format!("Saved {}", ui::display_path(&path)),
                Err(e) => format!("Export failed • {e}"),
            };
            self.refresh_project(false, cx)
        }
    }
    pub fn plot_action(&mut self, cmd: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = &mut self.viewer else { return };
        let n = v.gallery.len();
        match cmd {
            "Close" | "escape" => {
                self.viewer = None;
                self.focus.focus(w, cx)
            }
            "Back" | "left" => v.select((v.index + n - 1) % n),
            "Next" | "right" => v.select((v.index + 1) % n),
            "Zoom in" | "=" | "+" => v.scale(1.25),
            "Zoom out" | "-" => v.scale(0.8),
            "Fit" | "0" => v.fit(),
            "Copy" | "c" => {
                cx.write_to_clipboard(ClipboardItem::new_image(&v.image));
                v.note = "Image copied".into()
            }
            "Export" | "s" => {
                let name = format!("figure-{}.{}", v.index + 1, v.ext);
                self.prompt("Export figure", vec![], &name, w, cx)
            }
            _ => {}
        }
        cx.notify()
    }
    pub fn plot_panel(&self, w: &Window, cx: &Context<Self>) -> AnyElement {
        let v = self.viewer.as_ref().unwrap();
        let p = palette();
        let size = w.viewport_size();
        let inset = titlebar::inset(w);
        let (ww, wh) = (f32::from(size.width), f32::from(size.height) - inset);
        let (width, height) = ((ww - 84.).max(260.), (wh - 156.).max(160.));
        let scale = (width / v.width).min(height / v.height) * v.zoom;
        let (iw, ih) = (v.width * scale, v.height * scale);
        let limit = [((iw - width) / 2.).max(0.), ((ih - height) / 2.).max(0.)];
        let ox = v.offset[0].clamp(-limit[0], limit[0]);
        let oy = v.offset[1].clamp(-limit[1], limit[1]);
        let (x, y) = ((width - iw) / 2. + ox, (height - ih) / 2. + oy);
        let action = |cmd: &'static str, symbol: &str, text: &'static str| {
            hit(format!("figure-{cmd}"))
                .h(px(31.))
                .gap_2()
                .flex_none()
                .child(icon(symbol, p.sub))
                .child(text)
                .tooltip(move |w, cx| component::tooltip::Tooltip::new(cmd).build(w, cx))
                .on_click(cx.listener(move |s, _, w, cx| s.plot_action(cmd, w, cx)))
        };
        let mut area = div()
            .id("plot-area")
            .relative()
            .w(px(width))
            .h(px(height))
            .flex_none()
            .overflow_hidden()
            .bg(rgb(0x101015))
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, cx| {
                let delta = f32::from(e.delta.pixel_delta(px(20.)).y);
                if let Some(v) = s.viewer.as_mut() {
                    v.scale((delta * 0.006).clamp(-0.3, 0.3).exp());
                }
                cx.stop_propagation();
                cx.notify()
            }))
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                if let Some(v) = s.viewer.as_mut() {
                    let point = [
                        f32::from(e.position.x) - (ww - width) / 2.,
                        f32::from(e.position.y) - inset - (wh - height) / 2. - 8.,
                    ];
                    if let Some(old) = v.pointer
                        && e.pressed_button == Some(MouseButton::Left)
                    {
                        v.offset = [
                            (ox + point[0] - old[0]).clamp(-limit[0], limit[0]),
                            (oy + point[1] - old[1]).clamp(-limit[1], limit[1]),
                        ];
                    }
                    v.pointer = Some(point);
                    cx.notify()
                }
            }))
            .on_hover(cx.listener(|s, inside: &bool, _, cx| {
                if !inside && let Some(v) = &mut s.viewer {
                    v.pointer = None;
                    cx.notify()
                }
            }))
            .child(
                img(v.image.clone())
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(iw))
                    .h(px(ih)),
            );
        let mut info = format!("{} × {} px", v.width, v.height);
        if let Some([u, t]) = v.pointer
            && u >= x
            && t >= y
            && u <= x + iw
            && t <= y + ih
        {
            info = v.position((u - x) / scale, (t - y) / scale);
            if !v.axes.is_empty() {
                area = area
                    .child(
                        div()
                            .absolute()
                            .left(px(u))
                            .top_0()
                            .h_full()
                            .w(px(1.))
                            .bg(rgba(0xffffff55)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(t))
                            .left_0()
                            .w_full()
                            .h(px(1.))
                            .bg(rgba(0xffffff55)),
                    )
            }
        }
        let panel = col()
            .bg(rgb(p.paper))
            .rounded(px(15.))
            .overflow_hidden()
            .shadow_lg()
            .child(
                row()
                    .h(px(54.))
                    .px_3()
                    .gap_1()
                    .child(icon("chart-line", 0xff812f))
                    .child(
                        label(
                            format!("Figure {} / {}", v.index + 1, v.gallery.len()),
                            p.text,
                        )
                        .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(action("Back", "chevron-left", ""))
                    .child(action("Next", "chevron-right", ""))
                    .child(div().flex_1())
                    .child(action("Zoom out", "zoom-out", ""))
                    .child(label(format!("{:.0}%", v.zoom * 100.), p.sub))
                    .child(action("Zoom in", "zoom-in", ""))
                    .child(action("Fit", "maximize", "Fit"))
                    .child(div().flex_1())
                    .child(action(
                        "Copy",
                        "copy",
                        if width > 770. { "Copy" } else { "" },
                    ))
                    .child(action(
                        "Export",
                        "download",
                        if width > 770. { "Export" } else { "" },
                    ))
                    .child(action("Close", "x", "")),
            )
            .child(area)
            .child(
                row()
                    .h(px(38.))
                    .px_4()
                    .gap_3()
                    .text_size(px(12.))
                    .child(label(format!("Cell {}", v.gallery[v.index].0 + 1), p.sub))
                    .child(label(info, p.text).flex_1().truncate())
                    .child(
                        label(
                            if v.note.is_empty() {
                                "Scroll to zoom   ·   Drag to pan".into()
                            } else {
                                v.note.clone()
                            },
                            p.sub,
                        )
                        .max_w(px(width * 0.45))
                        .truncate(),
                    ),
            );
        titlebar::backdrop(w)
            .bg(rgba(0x040510cc))
            .flex()
            .items_center()
            .justify_center()
            .when(titlebar::windows_ui(), |bg| {
                bg.child(titlebar::dismiss_layer("plot-dismiss"))
            })
            .child(panel.when(titlebar::windows_ui(), |p| p.occlude()))
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::Axis;
    #[test]
    fn coordinates_support_log_and_inverted_scales() {
        let a = Axis {
            bounds: [10., 20., 110., 220., 1., 100., 9., -1.],
            log: [true, false],
            labels: Default::default(),
        };
        let [x, y] = a.at(60., 120.).unwrap();
        assert!((x - 10.).abs() < 1e-6 && y == 4.);
        assert!(a.at(9., 22.).is_none());
    }
}
