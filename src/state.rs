use super::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
// Historical settings.toml value for following the current theme.
pub const THEME_ACCENT: u32 = 0x8B9CFF;

#[derive(Deserialize, Serialize, Clone, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub plot_style: String,
    pub hidden: bool,
    pub show_minimap: bool,
    pub theme: String,
    pub icon_theme: String,
    pub harper: bool,
    pub run_history: bool,
    pub font_family: String,
    pub cell_radius: f32,
    pub syntax: HashMap<String, String>,
    pub shell: String,
    pub terminal_height: f32,
    pub scrollback: usize,
    pub font_size: f32,
    pub line_height: f32,
    pub autosave_ms: u64,
    pub wrap: bool,
    pub trace_ops: usize,
    pub trace_mb: usize,
    pub minimap: f32,
    pub left: f32,
    pub right: f32,
    pub primary: u32,
    pub python: String,
    pub shortcuts: HashMap<String, String>,
    pub large_grad: f64,
    pub small_grad: f64,
    pub update_warning: f64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            plot_style: "Ember".into(),
            hidden: false,
            show_minimap: true,
            theme: theme::DEFAULT_THEME.into(),
            icon_theme: symbols::THEMES[0].into(),
            harper: true,
            run_history: true,
            font_family: theme::FONT.into(),
            cell_radius: 8.,
            syntax: HashMap::new(),
            shell: String::new(),
            terminal_height: 264.,
            scrollback: 10000,
            font_size: 14.,
            line_height: 1.5,
            autosave_ms: 1800,
            wrap: false,
            trace_ops: 2048,
            trace_mb: 512,
            minimap: 48.,
            left: 204.,
            right: 440.,
            primary: THEME_ACCENT,
            python: String::new(),
            shortcuts: HashMap::new(),
            large_grad: 100.,
            small_grad: 1e-7,
            update_warning: 0.2,
        }
    }
}
pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("AXON_HOME").unwrap_or_else(|| {
        let user = std::env::var_os("HOME");
        #[cfg(windows)]
        let user = user.or_else(|| std::env::var_os("USERPROFILE"));
        PathBuf::from(user.unwrap_or_default())
            .join(".config/axon")
            .into_os_string()
    }))
}
impl Settings {
    pub fn load() -> Self {
        let p = home().join("settings.toml");
        if let Ok(s) = fs::read_to_string(&p) {
            let mut settings: Self = toml::from_str(&s).unwrap_or_else(|e| {
                eprintln!("{e}");
                Self::default()
            });
            fn bounded(value: f32, min: f32, max: f32, default: f32) -> f32 {
                if value.is_finite() {
                    value.clamp(min, max)
                } else {
                    default
                }
            }
            if !theme::THEMES.contains(&settings.theme.as_str()) {
                settings.theme = theme::DEFAULT_THEME.into();
            }
            if !symbols::THEMES.contains(&settings.icon_theme.as_str()) {
                settings.icon_theme = symbols::THEMES[0].into();
            }
            settings.font_size = bounded(settings.font_size, 9., 32., 14.);
            settings.cell_radius = bounded(settings.cell_radius, 0., 24., 12.);
            settings.terminal_height = bounded(settings.terminal_height, 115., 1200., 264.);
            settings.line_height = bounded(settings.line_height, 1., 3., 1.5);
            return settings;
        }
        let cfg = Self::default();
        let _ = fs::create_dir_all(home());
        let _ = atomic(&p, toml::to_string_pretty(&cfg).unwrap().as_bytes(), None);
        cfg
    }
}
#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Folds {
    pub input: HashSet<String>,
    pub output: HashSet<String>,
    pub section: HashSet<String>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub versions: HashMap<String, String>,
    pub interpreters: HashMap<PathBuf, String>,
    pub roots: Vec<PathBuf>,
    pub folders: Vec<PathBuf>,
    pub expanded: HashSet<PathBuf>,
    pub recent: Vec<PathBuf>,
    pub open: Vec<PathBuf>,
    pub folds: HashMap<PathBuf, Folds>,
}
impl Session {
    pub fn load() -> Self {
        fs::read(home().join("session.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
}
#[derive(Default)]
pub struct Lens {
    pub study: training::Study,
    pub wide: bool,
    pub details: bool,
    pub slices: bool,
    pub playback_id: usize,
    pub frame: usize,
    pub progress: f32,
    pub graph_zoom: f32,
    pub graph_center: Option<(f32, f32)>,
    pub graph_moved: bool,
    pub graph_drag: Option<(Point<Pixels>, (f32, f32))>,
    pub network_page: usize,
    pub links: crate::panel::Connections,
    pub sort: usize,
    pub operand: usize,
    pub graph_node: usize,
    pub vars: Vec<V>,
    pub object: V,
    pub ml: V,
    pub before_ml: Option<usize>,
    pub ml_stale: bool,
    pub pins: Vec<V>,
    pub trace: Vec<V>,
    pub previous: Vec<V>,
    pub step: usize,
    pub playing: bool,
    pub speed: usize,
    pub page: usize,
    pub view: usize,
    pub grad: bool,
    pub zoom: f32,
    pub recording_key: String,
    pub recording_source: String,
    pub mode: String,
    pub failure: String,
    pub measures: V,
    pub parameters: Vec<V>,
    pub findings: V,
    pub trends: HashMap<(String, String), Vec<f64>>,
    pub revision: usize,
    pub notice: String,
    pub filter: String,
    pub scale: usize,
    pub selected: Option<usize>,
}
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarkdownMode {
    #[default]
    Source,
    Split,
    Preview,
}

pub struct CellRun {
    pub key: String,
    pub source: String,
    pub visualize: bool,
}

pub struct Tab {
    pub markdown_mode: MarkdownMode,
    pub document_preview: Option<rich::DocumentPreview>,
    pub touched: HashSet<String>,
    pub cold_editors: std::collections::VecDeque<String>,
    pub mini_cache: std::cell::RefCell<HashMap<String, ui::Miniature>>,
    pub queue: std::collections::VecDeque<V>,
    pub inflight: Option<CellRun>,
    pub password: bool,
    pub last_check: Option<std::time::SystemTime>,
    pub id: usize,
    pub book: Book,
    pub path: Option<PathBuf>,
    pub original: Option<Arc<Vec<u8>>>,
    pub snapshot: PathBuf,
    pub rev: u64,
    pub dirty: bool,
    pub saving: bool,
    pub current: usize,
    pub anchor: Option<usize>,
    pub editing: bool,
    pub shape_errors: HashMap<String, Vec<lsp_types::Diagnostic>>,
    pub editors: HashMap<String, Entity<EditorState>>,
    pub last_caret: std::rc::Rc<std::cell::Cell<Option<(EntityId, usize)>>>,
    pub list: ListState,
    pub visible: Vec<usize>,
    pub folds: Folds,
    pub expanded: HashSet<String>,
    pub undo: Vec<Book>,
    pub redo: Vec<Book>,
    pub tx: Option<async_channel::Sender<V>>,
    pub python: String,
    pub state: String,
    pub running: String,
    pub times: HashMap<String, f64>,
    pub pid: u64,
    pub lens: Lens,
    pub sklearn_cells: HashSet<String>,
    pub live: live::Dashboard,
    pub pending_clear: bool,
    pub displays: HashMap<String, Vec<(String, usize)>>,
    pub stale: HashSet<String>,
    pub prompt: Option<String>,
    pub generation: usize,
}
impl Tab {
    pub fn new(
        id: usize,
        book: Book,
        path: Option<PathBuf>,
        bytes: Option<Vec<u8>>,
        python: String,
        folds: Folds,
    ) -> Self {
        let visible = book.visible(&folds.section);
        let list = ListState::new(visible.len(), ListAlignment::Top, px(200.));
        let mut tab = Self {
            markdown_mode: MarkdownMode::Source,
            document_preview: None,
            id,
            book,
            path: path.clone(),
            original: bytes.map(Arc::new),
            snapshot: recovery::snapshot(path.as_deref()),
            rev: 0,
            dirty: false,
            saving: false,
            current: 0,
            anchor: None,
            editing: false,
            shape_errors: Default::default(),
            editors: HashMap::new(),
            last_caret: Default::default(),
            touched: Default::default(),
            cold_editors: Default::default(),
            mini_cache: Default::default(),
            queue: Default::default(),
            inflight: None,
            password: false,
            last_check: path
                .as_ref()
                .and_then(|p| fs::metadata(p).ok()?.modified().ok()),
            list,
            visible,
            folds,
            expanded: HashSet::new(),
            undo: vec![],
            redo: vec![],
            tx: None,
            python,
            state: "Offline".into(),
            running: String::new(),
            times: HashMap::new(),
            pid: 0,
            live: Default::default(),
            sklearn_cells: HashSet::new(),
            lens: Lens {
                page: 5,
                zoom: 1.,
                speed: 2,
                ..Default::default()
            },
            pending_clear: false,
            displays: HashMap::new(),
            stale: HashSet::new(),
            prompt: None,
            generation: 0,
        };
        tab.refresh_lens_source(None);
        tab
    }
    pub fn is_markdown(&self) -> bool {
        self.path
            .as_deref()
            .and_then(Path::extension)
            .is_some_and(|ext| {
                ["md", "markdown", "mdown", "mkd"]
                    .iter()
                    .any(|suffix| ext.eq_ignore_ascii_case(suffix))
            })
    }
    pub fn is_text(&self) -> bool {
        !project::files::notebook(self.path.as_ref().unwrap_or(&self.snapshot))
    }
    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                if self.is_text() {
                    format!("Recovered {}.txt", self.id)
                } else {
                    format!("Untitled {}.ipynb", self.id)
                }
            })
    }
    pub fn selection(&self) -> std::ops::Range<usize> {
        let a = self.anchor.unwrap_or(self.current);
        a.min(self.current)..(a.max(self.current) + 1).min(self.book.cells.len())
    }
    pub fn refresh(&mut self) {
        self.refresh_lens_source(None);
        let fresh = self.book.visible(&self.folds.section);
        if self.visible != fresh {
            self.visible = fresh;
            self.list
                .splice(0..self.list.item_count(), self.visible.len())
        } else {
            self.list.remeasure()
        }
        self.current = self.current.min(self.book.cells.len().saturating_sub(1));
        self.anchor = None;
        let ids = self
            .book
            .cells
            .iter()
            .map(|c| &c.key)
            .collect::<HashSet<_>>();
        self.touched.retain(|key| ids.contains(key));
        self.cold_editors.retain(|key| ids.contains(key));
        self.editors.retain(|key, _| ids.contains(key));
        self.mini_cache.get_mut().retain(|key, _| ids.contains(key));
    }
    pub fn jump(&mut self, i: usize) {
        self.current = i.min(self.book.cells.len().saturating_sub(1));
        self.editing = false;
        if !self.visible.contains(&self.current) {
            self.folds.section.clear();
            self.refresh()
        }
        if let Some(pos) = self.visible.iter().position(|v| *v == self.current) {
            // GPUI's reveal calculation treats unmeasured rows as zero height.
            // Anchor by index for distant jumps and for cells taller than the viewport.
            if self
                .list
                .bounds_for_item(pos)
                .is_none_or(|b| b.size.height > self.list.viewport_bounds().size.height)
            {
                self.list.scroll_to(ListOffset {
                    item_ix: pos,
                    offset_in_item: px(0.),
                })
            } else {
                self.list.scroll_to_reveal_item(pos)
            }
        }
    }
    pub fn checkpoint(&mut self) {
        if self.undo.len() >= 64 {
            self.undo.remove(0);
        }
        self.undo.push(self.book.clone());
        self.redo.clear()
    }
    pub fn replay(&mut self, redo: bool) {
        let (source, dest) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(b) = source.pop() {
            dest.push(std::mem::replace(&mut self.book, b));
            self.editors.clear();
            self.refresh()
        }
    }
    pub fn event(&mut self, mut msg: V) -> bool {
        let key = msg["key"].as_str().unwrap_or("").to_string();
        let index = self
            .book
            .cells
            .iter()
            .position(|c| c.key == key && c.kind() == "code");
        let mut changed = false;
        match msg["event"].as_str().unwrap_or("") {
            "live" => self.live.receive(msg["run"].take()),
            "starting" => self.state = "Starting".into(),
            "ready" => {
                self.pid = msg["pid"].as_u64().unwrap_or(0);
                // Jupyter is connected, but the submitted cell can still be
                // waiting for pre-flight, plotting or run-history setup.
                self.state = if self.inflight.is_some() {
                    "Preparing"
                } else {
                    "Idle"
                }
                .into();
            }
            "busy" => {
                self.lens.ml_stale = true;
                self.running = key;
                self.state = match msg["mode"].as_str() {
                    Some("visualize") => "Recording",
                    Some("inspect") => "Inspecting",
                    Some("live") => "Training",
                    Some("metrics") => "Tracking",
                    _ => "Busy",
                }
                .into();
                self.pending_clear = false;
                for targets in self.displays.values_mut() {
                    targets.retain(|(k, _)| k != &self.running)
                }
                if let Some(i) = index {
                    self.book.cells[i].clear();
                    changed = true
                }
            }
            "output" => {
                let o = msg["output"].take();
                let display = o["transient"]["display_id"].as_str().map(str::to_owned);
                if o["output_type"] == "update_display_data" {
                    self.list.remeasure();
                    if let Some(targets) = display.and_then(|id| self.displays.get(&id)) {
                        for (k, j) in targets {
                            if let Some(c) = self.book.cells.iter_mut().find(|c| &c.key == k)
                                && c.outputs().get(*j).is_some()
                            {
                                let out = &mut c.edit()["outputs"][*j];
                                out["data"] = o["data"].clone();
                                out["metadata"] = o["metadata"].clone();
                                changed = true
                            }
                        }
                    }
                } else if let Some(i) = index {
                    let cell = &mut self.book.cells[i];
                    if o["output_type"] == "clear_output" {
                        self.pending_clear = o["wait"] == true;
                        for targets in self.displays.values_mut() {
                            targets.retain(|(k, _)| k != &key)
                        }
                        if !self.pending_clear {
                            cell.clear()
                        }
                    } else {
                        if self.pending_clear {
                            cell.clear();
                            self.pending_clear = false
                        }
                        if let Some(id) = display {
                            self.displays
                                .entry(id)
                                .or_default()
                                .push((key, cell.outputs().len()))
                        }
                        cell.output(o)
                    }
                    changed = true
                }
            }
            "done" => {
                self.state = "Idle".into();
                self.running.clear();
                self.prompt = None;
                if let Some(i) = index {
                    let t = msg["seconds"].as_f64().unwrap_or_default();
                    self.book.cells[i].edit()["execution_count"] = msg["count"].take();
                    self.times.insert(key.clone(), t);
                    if self.inflight.as_ref().is_some_and(|run| {
                        run.key == key && run.source == self.book.cells[i].source()
                    }) {
                        self.stale.remove(&key);
                    } else {
                        self.stale.insert(key.clone());
                    }
                    changed = true
                }
            }
            "prompt" => {
                self.password = msg["password"] == true;
                self.prompt = Some(msg["prompt"].as_str().unwrap_or("Input").into())
            }
            "reset" | "crash" => {
                self.live.disconnected(msg["event"] == "reset");
                self.queue.clear();
                self.inflight = None;
                self.pid = 0;
                self.state = "Offline".into();
                self.running.clear();
                self.prompt = None;
                self.displays.clear();
                let old = std::mem::take(&mut self.lens.study);
                self.lens = Lens {
                    study: training::Study {
                        intent: old.intent,
                        guards: old.guards,
                        baseline: old.baseline,
                        ..Default::default()
                    },
                    page: if self.prefers_sklearn() { 6 } else { 5 },
                    zoom: 1.,
                    speed: 2,
                    ..Default::default()
                };
            }
            "warning" => {
                self.running.clear();
                self.state = "Idle".into()
            }
            "history" => {
                let study = &mut self.lens.study;
                let record = msg["record"].take();
                if record["status"] == "ok"
                    && record["mode"] != "normal"
                    && record["mode"] != "live"
                    && let Some(c) = study
                        .active
                        .captures
                        .last_mut()
                        .filter(|c| c.cell == key && c.record.is_none())
                {
                    c.record = record["file"].as_str().map(str::to_owned);
                }
                study.history = record;
            }
            "lens" => {
                let automatic = msg["automatic"] == true;
                let data = &mut msg["data"];
                let lens = &mut self.lens;
                // A trace can carry comparison results too. The command owns
                // navigation, even if the cell failed after a partial pass.
                let visualize = data["trace"].is_array() && data["mode"] == "visualize";
                if let V::Array(a) = data["variables"].take() {
                    lens.vars = a
                }
                if data["preflight"].is_object() {
                    let report = data["preflight"].take();
                    if !automatic || report["ok"] != true {
                        lens.page = 4;
                        lens.study.section = 3;
                    }
                    lens.study.checks.insert(key.clone(), report);
                    lens.revision += 1;
                }
                if data["audit"].is_object() {
                    if let Some(n) = data["audit"]["registered"].as_u64() {
                        lens.study.registered = n;
                        lens.study.checks.clear();
                    }
                    lens.study.audit = data["audit"].take();
                    lens.page = 4;
                    lens.study.section = 3;
                    lens.revision += 1;
                }
                if let V::Array(a) = data["trace"].take() {
                    lens.study.record(&key, data);
                    lens.previous = if lens.recording_key == key {
                        std::mem::take(&mut lens.trace)
                    } else {
                        Vec::new()
                    };
                    lens.trace = a;
                    lens.links = crate::panel::Connections::new(&lens.trace);
                    lens.graph_zoom = 0.;
                    lens.graph_drag = None;
                    lens.details = false;
                    lens.slices = false;
                    lens.object = V::Null;
                    lens.selected = None;
                    lens.grad = false;
                    lens.recording_key = key.clone();
                    lens.recording_source = self
                        .inflight
                        .as_ref()
                        .filter(|run| run.key == key)
                        .map(|run| run.source.clone())
                        .unwrap_or_default();
                    lens.mode = lines(&data["mode"]);
                    lens.failure = lines(&data["failure"]);
                    if visualize {
                        lens.show_architecture();
                    } else if lens.trace.is_empty() || !lens.failure.is_empty() {
                        lens.page = 3;
                    } else {
                        lens.page = lens.network_tab();
                    }
                    lens.step_to(lens.links.start);
                    lens.revision += 1;
                    lens.notice = lines(&data["notice"]);
                    lens.measures = data["metrics"].take();
                    lens.findings = data["findings"].take();
                    lens.parameters = match data["parameters"].take() {
                        V::Array(v) => v,
                        _ => vec![],
                    };
                    if let Some(metrics) = lens.measures.as_object() {
                        for (name, value) in metrics {
                            if let Some(v) = value.as_f64() {
                                let trend =
                                    lens.trends.entry((key.clone(), name.clone())).or_default();
                                trend.push(v);
                                if trend.len() > 2048 {
                                    trend.remove(0);
                                }
                            }
                        }
                    }
                    if data["comparisons"]
                        .as_array()
                        .is_some_and(|v| !v.is_empty())
                    {
                        let results = data["comparisons"].take();
                        data["object"] = json!({"name":"Comparison","type":"Tensor check","comparisons":results});
                    }
                }
                if data["object"]["ml"].is_string() {
                    data["ml"] = data["object"].take();
                }
                if data["ml"].is_object() {
                    lens.ml = data["ml"].take();
                    lens.ml_stale = false;
                    lens.playing = false;
                    lens.open_ml();
                    lens.revision += 1;
                }
                if data["object"].is_object() {
                    lens.revision += 1;
                    lens.playing = false;
                    if data["object"]["name"] != lens.object["name"] {
                        lens.details = false;
                        lens.slices = false;
                        lens.view = 0;
                        lens.zoom = 1.;
                    }
                    lens.object = data["object"].take();
                    lens.grad = lens.object["showing_gradient"] == true;
                    if !visualize {
                        lens.page = 0;
                    }
                    lens.graph_node = 0;
                    lens.selected = None
                }
            }
            _ => {}
        }
        if changed && let Some(i) = index.and_then(|i| self.visible.iter().position(|x| *x == i)) {
            self.list.remeasure_items(i..i + 1)
        }
        changed
    }
}
#[cfg(test)]
mod tests {
    use super::{Book, Cell, Folds, Tab, json};
    #[test]
    fn lens_isolates_measures_by_cell_and_replaces_stale_inspections() {
        let mut t = Tab::new(
            1,
            Book::default(),
            None,
            None,
            "python".into(),
            Folds::default(),
        );
        t.event(json!({"event":"lens","data":{"object":{"name":"old","graph":[{}]}}}));
        for (key, value) in [("a", 1.), ("b", 9.), ("a", 2.)] {
            t.event(
                json!({"event":"lens","key":key,"data":{"trace":[],"metrics":{"score":value}}}),
            );
        }
        assert_eq!(t.lens.trends[&("a".into(), "score".into())], [1., 2.]);
        assert!(t.lens.object.is_null());
        t.event(
            json!({"event":"lens","key":"a","data":{"trace":[],"comparisons":[{"mismatches":2}]}}),
        );
        assert_eq!(t.lens.page, 0);
        assert!(t.lens.measures.is_null());
        assert_eq!(t.lens.object["comparisons"][0]["mismatches"], 2);
        t.event(json!({"event":"lens","data":{"object":{"name":"x","error":"missing"}}}));
        assert!(t.lens.object["comparisons"].is_null());
    }
    #[test]
    fn visualize_keeps_architecture_when_a_cell_also_checks_gradients() {
        let mut t = Tab::new(
            1,
            Book::default(),
            None,
            None,
            "python".into(),
            Folds::default(),
        );
        t.lens.network_page = 1;
        t.lens.page = 3;
        t.event(json!({"event":"lens","key":"train","data":{
            "mode":"visualize",
            "trace":[{"phase":"forward","op":"mm"},{"phase":"forward","op":"relu","parents":[0]}],
            "comparisons":[{"mismatches":1}]
        }}));
        assert_eq!(t.lens.page, 5);
        assert_eq!(t.lens.network_tab(), 5);
        assert_eq!(t.lens.object["comparisons"][0]["mismatches"], 1);
        // An explicit inspection still opens Tensor and keeps the graph available.
        t.event(json!({"event":"lens","data":{"object":{"name":"scores"}}}));
        assert_eq!(t.lens.page, 0);
        assert_eq!(t.lens.trace.len(), 2);
    }

    #[test]
    fn visualize_keeps_partial_graph_and_clears_it_on_empty_capture() {
        let mut t = Tab::new(
            1,
            Book::default(),
            None,
            None,
            "python".into(),
            Folds::default(),
        );
        t.lens.network_page = 2;
        t.event(json!({"event":"lens","key":"a","data":{
            "mode":"visualize","trace":[{"phase":"forward","op":"sin"}],"failure":"bad target"
        }}));
        assert_eq!(t.lens.page, 5);
        assert_eq!(t.lens.failure, "bad target");
        assert_eq!(t.lens.trace[0]["op"], "sin");
        t.event(json!({"event":"lens","key":"b","data":{"mode":"visualize","trace":[]}}));
        assert_eq!(t.lens.page, 5);
        assert!(t.lens.failure.is_empty() && t.lens.trace.is_empty());
        t.event(json!({"event":"lens","key":"c","data":{"mode":"metrics","trace":[]}}));
        assert_eq!(t.lens.page, 3);
    }

    #[test]
    fn ml_snapshots_expire_on_execution_and_reset() {
        let mut t = Tab::new(
            1,
            Book::default(),
            None,
            None,
            "python".into(),
            Folds::default(),
        );
        t.event(json!({"event":"lens","data":{"object":{"name":"X","shape":[8,2]}}}));
        t.event(json!({"event":"lens","data":{"object":{"ml":"model","name":"pipe"}}}));
        assert_eq!(t.lens.page, 6);
        assert_eq!(t.lens.object["name"], "X");
        assert_eq!(t.lens.ml["name"], "pipe");
        t.event(json!({"event":"busy","key":"a","mode":"normal"}));
        assert!(t.lens.ml_stale);
        t.event(json!({"event":"lens","data":{"ml":{"ml":"classification","matrix":[[8]]}}}));
        assert!(!t.lens.ml_stale);
        t.event(json!({"event":"reset"}));
        assert!(t.lens.ml.is_null());
    }

    #[test]
    fn display_updates_across_cells() {
        let mut b = Book::default();
        b.cells.push(Cell::new("code", ""));
        let mut t = Tab::new(1, b, None, None, "python".into(), Folds::default());
        let a = t.book.cells[0].key.clone();
        let b = t.book.cells[1].key.clone();
        t.event(json!({"event":"output","key":a,"output":{"output_type":"display_data","data":{"text/plain":"before"},"transient":{"display_id":"a"}}}));
        t.event(json!({"event":"output","key":b,"output":{"output_type":"update_display_data","data":{"text/plain":"after"},"metadata":{},"transient":{"display_id":"a"}}}));
        assert_eq!(t.book.cells[0].outputs()[0]["data"]["text/plain"], "after");
        assert!(t.book.cells[0].outputs()[0].get("transient").is_none());
        t.event(
            json!({"event":"output","key":a,"output":{"output_type":"clear_output","wait":true}}),
        );
        assert_eq!(t.book.cells[0].outputs().len(), 1);
        t.event(json!({"event":"output","key":a,"output":{"output_type":"stream","text":"ok","name":"stdout"}}));
        assert_eq!(t.book.cells[0].outputs()[0]["text"], "ok");
    }
}
