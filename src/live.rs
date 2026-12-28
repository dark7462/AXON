//! The bridge samples training. This view only consumes bounded numeric summaries.
use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use ui::*;

const HISTORY: usize = 12;

#[derive(Deserialize)]
struct Sample {
    step: u64,
    train: Option<f64>,
    val: Option<f64>,
}

#[derive(Deserialize)]
struct Report {
    id: String,
    stamp: String,
    cell: usize,
    status: String,
    seconds: f64,
    updated: u64,
    epoch: Option<u64>,
    total: Option<u64>,
    wait_ms: Option<f64>,
    alert: Option<String>,
    save_error: Option<bool>,
    points: Vec<Sample>,
    hardware: V,
}

impl Report {
    fn active(&self) -> bool {
        matches!(self.status.as_str(), "Running" | "Stalled")
    }
    fn step(&self) -> u64 {
        self.points.last().map_or(0, |s| s.step)
    }
    fn eta(&self) -> Option<f64> {
        let total = self.total?;
        let step = self.step();
        (self.active() && step > 0 && total > step)
            .then(|| self.seconds / step as f64 * (total - step) as f64)
    }
    fn latest(&self, val: bool) -> Option<f64> {
        self.points
            .iter()
            .rev()
            .find_map(|s| if val { s.val } else { s.train })
    }
    fn color(&self) -> u32 {
        let p = palette();
        match self.status.as_str() {
            "Running" | "Completed" => p.green,
            "Failed" | "Crashed" => p.red,
            _ => p.gold,
        }
    }
}

#[derive(Default)]
pub struct Dashboard {
    pub open: bool,
    runs: Vec<Report>,
    attached: Option<String>,
    selected: Option<String>,
    compare: Option<String>,
    raw_only: bool,
    help: bool,
    revision: usize,
    #[cfg(feature = "ui-smoke")]
    toolbar: ScrollHandle,
    #[cfg(feature = "ui-smoke")]
    rows: ScrollHandle,
}

impl Dashboard {
    pub fn attached(&self) -> bool {
        self.attached.is_some()
    }
    pub fn color(&self) -> u32 {
        let p = palette();
        match self.runs.first() {
            Some(r) if r.alert.is_some() => p.red,
            Some(r) if r.active() => r.color(),
            _ => p.cyan,
        }
    }
    fn get(&self, id: &Option<String>) -> Option<&Report> {
        self.runs.iter().find(|r| Some(&r.id) == id.as_ref())
    }
    fn merge(&mut self, report: Report) {
        if report.points.len() > 1024 {
            return;
        }
        self.runs.retain(|r| r.id != report.id);
        self.runs.push(report);
        self.runs.sort_by(|a, b| b.id.cmp(&a.id));
        self.runs.truncate(HISTORY);
    }
    pub fn receive(&mut self, value: V) {
        let Ok(report) = serde_json::from_value::<Report>(value) else {
            return;
        };
        if self.attached.as_ref() != Some(&report.id) {
            self.selected = Some(report.id.clone());
            self.compare = None;
            self.help = false;
        }
        self.attached = report.active().then(|| report.id.clone());
        self.merge(report);
    }
    pub fn disconnected(&mut self, reset: bool) {
        if let Some(id) = self.attached.take()
            && let Some(r) = self.runs.iter_mut().find(|r| r.id == id)
        {
            r.status = if reset { "Interrupted" } else { "Disconnected" }.into();
        }
    }
}

pub fn folder(t: &Tab) -> PathBuf {
    let path = t.path.as_ref().unwrap_or(&t.snapshot);
    #[cfg(windows)]
    let path = dunce::simplified(path);
    let key = Sha256::digest(path.as_os_str().as_encoded_bytes());
    home().join("live-training").join(base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        key,
    ))
}

fn read_reports(dir: &Path) -> Vec<Report> {
    let mut files = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.path().extension().is_some_and(|ext| ext == "json")
                && e.file_type().is_ok_and(|f| f.is_file())
                && e.metadata().is_ok_and(|m| m.len() < 512 * 1024)
        })
        .map(|e| e.path())
        .collect::<Vec<_>>();
    files.sort_unstable();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    files
        .into_iter()
        .rev()
        .take(HISTORY)
        .filter_map(|file| {
            let mut r: Report = serde_json::from_slice(&fs::read(&file).ok()?).ok()?;
            if file.file_stem()?.to_str()? != r.id {
                return None;
            }
            if r.active() && now.saturating_sub(r.updated) > 10 {
                r.status = "Disconnected".into();
            }
            Some(r)
        })
        .collect()
}

impl Axon {
    pub fn open_live(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(w, cx);
        let t = self.current();
        for editor in t.editors.values() {
            editor.update(cx, |e, cx| e.clear_hover_state(cx));
        }
        t.live.open = true;
        t.live.revision += 1;
        let (id, revision, dir) = (t.id, t.live.revision, folder(t));
        cx.spawn(async move |weak, cx| {
            loop {
                let path = dir.clone();
                let reports = cx
                    .background_executor()
                    .spawn(async move { read_reports(&path) })
                    .await;
                let poll = weak
                    .update(cx, |s, cx| {
                        let t = s.current();
                        let d = &mut t.live;
                        if t.id != id || !d.open || revision != d.revision {
                            return false;
                        }
                        let mut poll = false;
                        for r in reports {
                            if d.attached.as_ref() == Some(&r.id)
                                || d.runs.iter().any(|old| {
                                    old.id == r.id && !old.active() && old.status != "Disconnected"
                                })
                            {
                                continue;
                            }
                            poll |= r.active();
                            d.merge(r);
                        }
                        cx.notify();
                        poll
                    })
                    .unwrap_or(false);
                if !poll {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
        cx.notify();
    }
}

fn duration(seconds: f64) -> String {
    let s = seconds.round() as u64;
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, s / 60 % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}
fn number(x: f64) -> String {
    if x != 0. && !(0.001..10000.).contains(&x.abs()) {
        format!("{x:.2e}")
    } else {
        format!("{x:.4}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}
fn value(x: Option<f64>) -> String {
    x.map(number).unwrap_or_else(|| "—".into())
}
fn dot(color: u32) -> Div {
    div().flex_none().size(px(7.)).rounded_full().bg(rgb(color))
}
fn card() -> Div {
    let p = palette();
    col()
        .bg(rgb(p.side))
        .border_1()
        .border_color(rgb(p.border))
        .rounded(px(11.))
        .p_4()
        .gap_3()
}
fn heading(text: &'static str) -> Div {
    label(text, palette().text)
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
}
fn stat(title: &'static str, text: String, color: u32) -> Div {
    col()
        .flex_1()
        .gap_1()
        .child(label(title, palette().sub).text_size(px(11.)))
        .child(
            label(text, color)
                .text_size(px(17.))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate(),
        )
}

fn hardware(r: &Report) -> Div {
    let p = palette();
    let hw = &r.hardware;
    let mut body = card().justify_between().child(
        row()
            .gap_2()
            .child(icon("cpu", p.sub))
            .child(heading("Hardware")),
    );
    for (title, key, total, color) in [
        ("GPU", "gpu", None, p.cyan),
        ("VRAM", "vram", Some("capacity"), p.blue),
        ("CPU", "cpu", None, p.purple),
        ("RAM", "ram", Some("memory"), p.gold),
    ] {
        let reading = hw[key].as_f64();
        let cap = total
            .map_or(Some(100.), |k| hw[k].as_f64())
            .filter(|v| *v > 0.);
        let (text, fraction) = match reading.zip(cap) {
            Some((n, max)) => (
                if total.is_none() {
                    format!("{n:.0}%")
                } else {
                    let gb = 1024_f64.powi(3);
                    format!("{:.1} / {:.1} GiB", n / gb, max / gb)
                },
                (n / max).clamp(0., 1.) as f32,
            ),
            None => ("Unavailable".to_string(), 0.),
        };
        body = body.child(
            col()
                .gap_1()
                .child(
                    row()
                        .justify_between()
                        .child(label(title, p.sub))
                        .child(label(text, p.text).text_size(px(12.))),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(5.))
                        .bg(rgb(p.border))
                        .rounded_full()
                        .child(
                            div()
                                .h_full()
                                .w(relative(fraction))
                                .rounded_full()
                                .bg(rgb(color)),
                        ),
                ),
        );
    }
    body.child(
        row()
            .justify_between()
            .child(label("Loader wait", p.sub))
            .child(label(
                r.wait_ms
                    .map_or_else(|| "—".into(), |ms| format!("{ms:.1} ms")),
                p.text,
            )),
    )
    .child(label("System totals · last sample", p.comment).text_size(px(11.)))
}

fn series(r: &Report, val: bool, smooth: bool) -> Vec<(u64, f64)> {
    let mut prior = None;
    r.points
        .iter()
        .filter_map(|s| {
            let x = if val { s.val } else { s.train }?;
            let y = if smooth {
                prior.map_or(x, |v: f64| 0.8 * v + 0.2 * x)
            } else {
                x
            };
            prior = Some(y);
            Some((s.step, y))
        })
        .collect()
}

fn graph(r: &Report, baseline: Option<&Report>, raw_only: bool) -> Div {
    let p = palette();
    let last = r.step().max(baseline.map_or(0, Report::step)).max(1);
    let mut paths = vec![];
    let mut legend = row().gap_3().flex_wrap();
    for (run, val, color, title) in [
        (Some(r), false, p.cyan, "Train"),
        (Some(r), true, p.gold, "Validation"),
        (baseline, false, p.blue, "B train"),
        (baseline, true, p.purple, "B validation"),
    ] {
        let Some(run) = run else { continue };
        let raw = series(run, val, false);
        if raw.is_empty() {
            continue;
        }
        legend = legend.child(
            row()
                .child(dot(color))
                .child(label(title, p.sub))
                .child(label(value(run.latest(val)), p.text)),
        );
        let smooth = !raw_only && raw.len() > 2;
        paths.push((raw, color, smooth));
        if smooth {
            paths.push((series(run, val, true), color, false))
        }
    }
    if paths.is_empty() {
        return col()
            .flex_1()
            .justify_center()
            .items_center()
            .gap_2()
            .child(icon("activity", p.sub).size(px(27.)))
            .child(label(
                if r.active() {
                    "Waiting for a loss sample…"
                } else {
                    "No loss samples"
                },
                p.text,
            ))
            .child(label("Use log(loss) inside your loop.", p.sub));
    }
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for (_, x) in paths.iter().flat_map(|(pts, _, _)| pts) {
        lo = lo.min(*x);
        hi = hi.max(*x);
    }
    let scale = if lo == 0. && hi == 0. {
        1.
    } else {
        lo.abs().max(hi.abs())
    };
    let (mut a, mut b) = (lo / scale, hi / scale);
    if a == b {
        a -= 0.1;
        b += 0.1
    }
    let mut ticks = col()
        .h_full()
        .justify_between()
        .w(px(66.))
        .text_size(px(11.));
    for i in 0..=4 {
        let n = (b - (b - a) * i as f64 / 4.) * scale;
        ticks = ticks.child(label(number(n), p.sub));
    }
    let chart = canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height) - 16.;
            let at = |x: f32, y: f32| {
                bounds.origin + point(px(4. + x * (width - 8.)), px(8. + y * height))
            };
            for i in 0..=4 {
                let y = i as f32 / 4.;
                w.paint_quad(fill(
                    Bounds::new(at(0., y), size(px(width - 4.), px(1.))),
                    rgb(p.border),
                ));
            }
            for (pts, color, faint) in paths {
                let mut path = PathBuilder::stroke(px(if faint { 1. } else { 2. }));
                let mut end = at(0., 0.);
                for (i, (step, v)) in pts.iter().enumerate() {
                    end = at(
                        *step as f32 / last as f32,
                        ((b - v / scale) / (b - a)) as f32,
                    );
                    if i == 0 {
                        path.move_to(end)
                    } else {
                        path.line_to(end)
                    }
                }
                if pts.len() > 1
                    && let Ok(line) = path.build()
                {
                    w.paint_path(line, rgba((color << 8) | if faint { 70 } else { 255 }));
                }
                if !faint {
                    w.paint_quad(quad(
                        Bounds::new(end - point(px(3.5), px(3.5)), size(px(7.), px(7.))),
                        px(4.),
                        rgb(color),
                        px(1.),
                        rgb(p.side),
                        BorderStyle::default(),
                    ));
                }
            }
        },
    )
    .flex_1()
    .h_full();
    col()
        .gap_2()
        .flex_1()
        .child(legend.text_size(px(11.)))
        .child(row().flex_1().child(ticks).child(chart))
        .child(
            row()
                .pl(px(70.))
                .justify_between()
                .text_size(px(11.))
                .child(label("0", p.sub))
                .child(label("Step", p.sub))
                .child(label(last.to_string(), p.sub)),
        )
}

const EXAMPLE: &str = "from axon_live import log\n\n# Inside the training loop, once per step\nlog(loss, val_loss, epoch=epoch, total_steps=total_steps)";

fn help(cx: &Context<Axon>) -> Div {
    let p = palette();
    card().child(row().child(heading("Capture a training loop")).child(div().flex_1())
        .child(hit("copy-log").child(icon("copy",p.sub)).child("Copy snippet")
            .on_click(cx.listener(|_,_,_,cx|cx.write_to_clipboard(ClipboardItem::new_string(EXAMPLE.into()))))))
        .child(label("Run & track executes the selected cell. Each scalar PyTorch backward call counts as a step. AXON also checks for val_loss, epoch and total_steps.",p.sub))
        .child(label("For precise steps or other frameworks, import log in the cell and call it inside the loop. This replaces automatic capture.",p.sub))
        .child(col().rounded_md().bg(rgb(p.bg)).p_3().font_family(theme::FONT)
            .children(EXAMPLE.lines().map(|line|label(line.to_owned(),if line.starts_with('#'){p.comment}else{p.cyan}))))
}

impl Axon {
    pub fn live_panel(&self, w: &Window, cx: &Context<Self>) -> AnyElement {
        let p = palette();
        let t = self.tab();
        let d = &t.live;
        let width = (f32::from(w.viewport_size().width) - 40.).clamp(300., 960.);
        let height = (f32::from(w.viewport_size().height) - titlebar::inset(w) - 44.).max(220.);
        let selected = d.get(&d.selected).or(d.runs.first());
        let baseline = d
            .get(&d.compare)
            .filter(|b| selected.is_some_and(|r| b.id != r.id));
        let code = t
            .book
            .cells
            .get(t.current)
            .is_some_and(|c| c.kind() == "code");
        let mut header = row()
            .h(px(58.))
            .flex_none()
            .px_4()
            .gap_2()
            .border_b_1()
            .border_color(rgb(p.border))
            .child(icon("activity", p.cyan).size(px(20.)))
            .child(heading("Live training").text_size(px(17.)))
            .child(div().flex_1().min_w_0().when(width > 580., |el| {
                el.child(label(t.title(), p.sub).truncate())
            }));
        if selected.is_some_and(|r| !r.points.is_empty()) && width > 520. {
            header = header.child(
                hit("live-help")
                    .child(icon("code", p.sub))
                    .child("Logging")
                    .on_click(cx.listener(|s, _, _, cx| {
                        let d = &mut s.current().live;
                        d.help = !d.help;
                        cx.notify();
                    })),
            );
        }
        if d.attached() {
            header = header.child(
                button("Interrupt", "square", "Interrupt", p.red, cx).bg(rgba((p.red << 8) | 22)),
            );
        } else if t.inflight.is_some() || !t.queue.is_empty() {
            header = header.child(label("Kernel busy", p.gold));
        } else if code {
            header = header
                .when(width > 480., |el| {
                    el.child(label(format!("Cell {}", t.current + 1), p.sub))
                })
                .child(
                    row()
                        .id("live-run")
                        .rounded_md()
                        .px_3()
                        .py_1()
                        .cursor_pointer()
                        .gap_2()
                        .bg(rgb(p.green))
                        .text_color(rgb(p.bg))
                        .font_weight(FontWeight::SEMIBOLD)
                        .hover(|b| b.bg(rgb(p.cyan)).text_color(rgb(p.bg)))
                        .child(icon("play", p.bg))
                        .child("Run & track")
                        .on_click(cx.listener(|s, _, _, cx| {
                            let i = s.tab().current;
                            if s.tab().inflight.is_none() && !s.tab().live.attached() {
                                s.run_indices(vec![i], "live", cx);
                                cx.notify();
                            }
                        })),
                );
        } else {
            header = header.child(label("Select a code cell", p.gold));
        }
        header = header.child(
            hit("live-close")
                .child(icon("x", p.sub))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.current().live.open = false;
                    cx.notify();
                })),
        );
        #[cfg(feature = "ui-smoke")]
        let header = header.id("live-toolbar").track_scroll(&d.toolbar);
        let mut content = col()
            .id("live-content")
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .gap_3();
        if !self.message.is_empty() {
            content = content.child(label(self.message.clone(), p.gold).flex_none());
        }
        if d.help && selected.is_some_and(|r| !r.points.is_empty()) {
            content = content.child(help(cx).flex_none());
        }
        if let Some(r) = selected {
            let step = r.step();
            let progress = if let Some(total) = r.total.filter(|n| *n > 0) {
                format!("{step} / {total}")
            } else {
                step.to_string()
            };
            let mut status = row().gap_3().px_2().flex_none().flex_wrap().child(
                col()
                    .min_w(px(176.))
                    .gap_1()
                    .child(
                        row()
                            .gap_2()
                            .child(dot(r.color()))
                            .child(heading("Run A"))
                            .child(label(r.status.clone(), r.color())),
                    )
                    .child(
                        label(format!("{} · Cell {}", r.stamp, r.cell), p.sub).text_size(px(11.)),
                    ),
            );
            for item in [
                stat("Step", progress, p.text),
                stat(
                    "Epoch",
                    r.epoch.map_or("—".into(), |n| n.to_string()),
                    p.text,
                ),
                stat("Elapsed", duration(r.seconds), p.text),
                stat("ETA", r.eta().map_or("—".into(), duration), p.text),
            ] {
                status = status.child(item.min_w(px(72.)));
            }
            content = content.child(status);
            for warning in [
                r.alert.as_deref(),
                (r.status == "Stalled")
                    .then_some("No new loss sample for 60 seconds. The kernel is still alive."),
                (r.save_error == Some(true)).then_some("Could not save this dashboard to disk."),
                (r.active() && d.attached.as_ref() != Some(&r.id)).then_some(
                    "Following a saved run. Controls are available only in the original kernel.",
                ),
            ]
            .into_iter()
            .flatten()
            {
                let color = if Some(warning) == r.alert.as_deref() {
                    p.red
                } else {
                    p.gold
                };
                content = content.child(
                    row()
                        .flex_none()
                        .gap_2()
                        .p_2()
                        .rounded_md()
                        .bg(rgba((color << 8) | 22))
                        .child(icon("circle-alert", color))
                        .child(label(warning.to_owned(), color)),
                );
            }
            let chart = card()
                .h(px(298.))
                .child(
                    row().child(heading("Loss")).child(div().flex_1()).child(
                        hit("smooth")
                            .text_size(px(11.))
                            .text_color(rgb(if d.raw_only { p.sub } else { p.cyan }))
                            .bg(rgb(p.raised))
                            .child(if d.raw_only {
                                "Raw only"
                            } else {
                                "Raw + EMA (0.2)"
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                let d = &mut s.current().live;
                                d.raw_only = !d.raw_only;
                                cx.notify();
                            })),
                    ),
                )
                .child(graph(r, baseline, d.raw_only));
            content = if width > 720. {
                content.child(
                    row()
                        .flex_none()
                        .gap_3()
                        .child(chart.flex_1())
                        .child(hardware(r).w(px(232.)).h(px(298.))),
                )
            } else {
                content
                    .child(chart.flex_none())
                    .child(hardware(r).flex_none())
            };
            let mut runs = col().gap_1().flex_none().child(
                row()
                    .px_1()
                    .gap_2()
                    .child(icon("clock", p.sub))
                    .child(heading("Recent runs"))
                    .child(div().flex_1())
                    .child(
                        label(
                            if d.runs.len() == 1 {
                                "Track a second run to compare"
                            } else {
                                "Compare overlays a second run"
                            },
                            p.sub,
                        )
                        .text_size(px(11.)),
                    ),
            );
            for (i, item) in d.runs.iter().enumerate() {
                let a = item.id == r.id;
                let b = baseline.is_some_and(|base| base.id == item.id);
                let id = item.id.clone();
                let select = hit(format!("view-run-{i}"))
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(dot(if item.alert.is_some() {
                        p.red
                    } else {
                        item.color()
                    }))
                    .child(
                        label(format!("Cell {}   ·   {}", item.cell, item.stamp), p.text)
                            .truncate(),
                    )
                    .child(div().flex_1())
                    .when(width > 760., |el| {
                        el.child(label(item.status.clone(), item.color()).w(px(95.)))
                    })
                    .when(width > 540., |el| {
                        el.child(label(format!("{} steps", item.step()), p.sub).w(px(87.)))
                            .child(
                                label(
                                    format!("Train  {}", value(item.latest(false))),
                                    if b { p.blue } else { p.cyan },
                                )
                                .w(px(106.)),
                            )
                            .child(
                                label(
                                    format!("Val  {}", value(item.latest(true))),
                                    if b { p.purple } else { p.gold },
                                )
                                .w(px(94.)),
                            )
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let d = &mut s.current().live;
                        if d.compare.as_ref() == Some(&id) {
                            d.compare = None
                        }
                        d.selected = Some(id.clone());
                        cx.notify();
                    }));
                let id = item.id.clone();
                runs = runs.child(
                    row()
                        .rounded_md()
                        .pr_2()
                        .bg(rgb(if a || b { p.selected } else { p.side }))
                        .h(px(34.))
                        .child(select)
                        .child(
                            hit(format!("compare-{i}"))
                                .w(px(88.))
                                .justify_center()
                                .text_color(rgb(if b {
                                    p.purple
                                } else if a {
                                    p.cyan
                                } else {
                                    p.sub
                                }))
                                .child(if a {
                                    "A · Viewing"
                                } else if b {
                                    "B · Remove"
                                } else {
                                    "+ Compare"
                                })
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if !a {
                                        s.current().live.compare = (!b).then(|| id.clone());
                                        cx.notify();
                                    }
                                })),
                        ),
                );
            }
            #[cfg(feature = "ui-smoke")]
            let runs = runs.id("live-rows").track_scroll(&d.rows);
            content = content.child(runs);
        }
        if selected.is_none_or(|r| r.points.is_empty()) {
            content = content.child(help(cx).flex_none());
        }
        let panel = col()
            .w(px(width))
            .max_h(px(height))
            .rounded(px(15.))
            .bg(rgb(p.paper))
            .border_1()
            .border_color(rgb(p.border))
            .shadow_lg()
            .overflow_hidden()
            .text_size(px(12.))
            .child(header)
            .child(content)
            .child(
                row()
                    .flex_none()
                    .border_t_1()
                    .border_color(rgb(p.border))
                    .h(px(36.))
                    .px_4()
                    .child(icon("hard-drive", p.sub))
                    .child(
                        label(
                            if !self.settings.run_history {
                                "Run history paused · session only"
                            } else if t.path.is_none() {
                                "Save the notebook before tracking to reopen runs by path"
                            } else {
                                "Saved locally · tracked cells continue after closing AXON"
                            },
                            p.sub,
                        )
                        .truncate(),
                    )
                    .child(div().flex_1())
                    .child(label("Esc to close", p.comment)),
            );
        titlebar::backdrop(w)
            .bg(rgba(0x040510bb))
            .flex()
            .items_center()
            .justify_center()
            .child(panel)
            .into_any_element()
    }
}

#[cfg(feature = "ui-smoke")]
pub fn smoke(view: Entity<Axon>, w: &mut Window, cx: &mut App) {
    const CODE: &str = r#"from axon_live import log
import math, time
trial = globals().get('trial', 0) + 1
for i in range(1, 81):
    x = 2 * math.exp(-i / (13 + trial * 4))
    log(x + .35 + .17 * math.sin(i * 2), x + .48 + .10 * math.sin(i) if i % 4 == 0 else None, epoch=(i-1)//20+1, total_steps=80, wait_ms=3.4)
    time.sleep(.02 if trial == 1 else .06)"#;
    w.set_window_title("AXON Live Smoke");
    w.spawn(cx, async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(650))
            .await;
        let reopen = std::env::var_os("AXON_LIVE_REOPEN").is_some();
        cx.update(|w, cx| {
            view.update(cx, |s, cx| {
                if !reopen {
                    s.action("New", w, cx);
                    let path = s.dir.join("training.ipynb");
                    let t = s.current();
                    t.book.cells[0] = Cell::new("code", CODE);
                    let bytes = t.book.encode(false).unwrap();
                    axon_notebook::create_new(&path, &bytes).unwrap();
                    t.path = Some(path);
                    t.original = Some(Arc::new(bytes));
                    t.refresh();
                }
                s.action("Live training", w, cx);
                assert!(s.tab().tx.is_none());
            })
        })
        .unwrap();
        if reopen {
            for _ in 0..120 {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                if cx
                    .update(|_, cx| {
                        let t = view.read(cx).tab();
                        assert!(t.tx.is_none());
                        t.live.runs.len() == 2
                            && t.live.runs[0].step() == 80
                            && !t.live.runs[0].active()
                    })
                    .unwrap()
                {
                    break;
                }
            }
            cx.background_executor()
                .timer(Duration::from_millis(350))
                .await;
            cx.update(|w, cx| {
                let t = view.read(cx).tab();
                assert_eq!(t.live.runs[0].status, "Completed");
                assert_eq!(t.live.runs[0].step(), 80);
                let row = t.live.rows.bounds_for_item(2).unwrap();
                crate::edit_smoke::click_at(point(row.right() - px(48.), row.center().y), 1, w, cx);
            })
            .unwrap();
            cx.update(|_, cx| {
                let d = &view.read(cx).tab().live;
                assert_eq!(d.get(&d.compare).unwrap().points.len(), 80);
            })
            .unwrap();
            eprintln!("AXON LIVE COMPARE");
            cx.background_executor().timer(Duration::from_secs(2)).await;
            cx.update(|w, cx| {
                w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
                assert!(!view.read(cx).tab().live.open);
                eprintln!("AXON LIVE PASS");
                cx.quit();
            })
            .unwrap();
            return;
        }
        eprintln!("AXON LIVE EMPTY");
        cx.background_executor()
            .timer(Duration::from_millis(1200))
            .await;
        for count in 1..=2 {
            cx.update(|w, cx| {
                let toolbar = &view.read(cx).tab().live.toolbar;
                let index = if count == 1 { 4 } else { 5 };
                let button = toolbar.bounds_for_item(index).unwrap();
                crate::edit_smoke::click_at(button.center(), 1, w, cx);
            })
            .unwrap();
            let mut streaming = false;
            let mut done = false;
            for _ in 0..200 {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                done = cx
                    .update(|_, cx| {
                        let t = view.read(cx).tab();
                        if t.live.runs.len() != count {
                            return false;
                        }
                        let r = &t.live.runs[0];
                        streaming |= r.active() && r.step() > 0 && r.step() < 80;
                        if count == 2 {
                            return streaming;
                        }
                        t.inflight.is_none() && r.status == "Completed" && r.step() == 80
                    })
                    .unwrap();
                if done {
                    break;
                }
            }
            assert!(streaming && done, "Live run {count}");
            if count == 1 {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
            }
        }
        cx.update(|_, cx| {
            let t = view.read(cx).tab();
            assert!(t.live.attached());
            assert!(t.book.cells[0].outputs().is_empty());
            assert_eq!(read_reports(&folder(t)).len(), 2);
            eprintln!("AXON LIVE DETACH");
            cx.quit();
        })
        .unwrap();
    })
    .detach()
}

#[cfg(test)]
mod tests {
    use super::{Dashboard, Report, read_reports, series};
    use serde_json::{Value as V, json};
    use std::fs;

    fn sample(id: &str) -> V {
        json!({
            "id":id, "stamp":"09:45", "updated":1, "cell":3, "status":"Running",
            "seconds":10., "hardware":{}, "total":100,
            "points":[{"step":1,"train":5.,"val":3.},{"step":20,"train":0.}]
        })
    }

    #[test]
    fn sparse_validation_and_eta_use_real_steps() {
        let r: Report = serde_json::from_value(sample("a")).unwrap();
        assert_eq!(series(&r, false, true), vec![(1, 5.), (20, 4.)]);
        assert_eq!(series(&r, true, false), vec![(1, 3.)]);
        assert_eq!(r.eta(), Some(40.));
    }

    #[test]
    fn comparison_survives_updates_and_disconnect() {
        let mut d = Dashboard::default();
        let mut old = sample("a");
        old["status"] = json!("Completed");
        d.receive(old);
        d.receive(sample("b"));
        d.compare = Some("a".into());
        d.receive(sample("b"));
        assert_eq!(d.runs.len(), 2);
        assert_eq!(d.get(&d.compare).unwrap().status, "Completed");
        d.disconnected(false);
        assert_eq!(d.get(&d.selected).unwrap().status, "Disconnected");
        assert!(!d.attached());
    }

    #[test]
    fn stale_snapshot_is_not_shown_as_running() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.json"), sample("a").to_string()).unwrap();
        fs::write(dir.path().join("b.json"), "{").unwrap();
        let restored = read_reports(dir.path());
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].status, "Disconnected");
    }
}
