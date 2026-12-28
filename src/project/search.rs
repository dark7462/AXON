//! Workspace traversal and matching run off the UI thread. Each picker owns its
//! file list, and each query owns a token that expires on edit or dismissal.
use super::*;
use regex::{Regex, RegexBuilder};
use std::{
    ops::Range,
    sync::{OnceLock, Weak},
};
mod picker;
#[cfg(test)]
mod tests;

const LIMIT: usize = 500;

#[derive(Clone, Copy, Default)]
struct Filters {
    case: bool,
    word: bool,
    regex: bool,
}

impl Filters {
    fn compile(self, query: &str) -> Result<Regex, String> {
        let mut pattern = if self.regex {
            query.to_owned()
        } else {
            regex::escape(query)
        };
        if self.word {
            pattern = format!(r"\b(?:{pattern})\b");
        }
        RegexBuilder::new(&pattern)
            .case_insensitive(!self.case)
            .build()
            .map_err(|e| {
                e.to_string()
                    .lines()
                    .last()
                    .unwrap_or("Invalid pattern")
                    .to_owned()
            })
    }
}

#[derive(Clone)]
pub struct Match {
    pub path: PathBuf,
    label: String,
    preview: String,
    highlights: Vec<Range<usize>>,
    location: Option<Location>,
}

#[derive(Clone)]
struct Location {
    cell: usize,
    range: Range<usize>,
    text: String,
    position: String,
}

#[derive(Default)]
struct Results {
    items: Vec<Match>,
    limited: bool,
}

fn scan(roots: &[PathBuf], hidden: bool, mut visit: impl FnMut(PathBuf, String) -> bool) -> bool {
    let mut files = 0;
    let mut stack: Vec<_> = roots.iter().rev().map(|p| (p.clone(), p)).collect();
    while let Some((dir, root)) = stack.pop() {
        let Ok(children) = files::entries(&dir, hidden) else {
            continue;
        };
        for (path, folder, link) in children {
            if link {
                continue;
            }
            if folder {
                if !matches!(
                    path.file_name().and_then(|x| x.to_str()),
                    Some(
                        ".git"
                            | ".venv"
                            | "__pycache__"
                            | "node_modules"
                            | "target"
                            | ".ipynb_checkpoints"
                            | "venv"
                            | ".cache"
                    )
                ) {
                    stack.push((path, root));
                }
                continue;
            }
            files += 1;
            if files > 25_000 {
                return true;
            }
            let rel = path.strip_prefix(root).unwrap().to_string_lossy();
            #[cfg(windows)]
            let rel: std::borrow::Cow<'_, str> = std::borrow::Cow::Owned(rel.replace('\\', "/"));
            let label = if roots.len() > 1 {
                format!("{}/{rel}", ui::display_path(root))
            } else {
                rel.into_owned()
            };
            if !visit(path, label) {
                return true;
            }
        }
    }
    false
}

// Keep the matched portion visible even far into a line. All editor and
// highlight offsets are UTF-8 byte offsets, while columns count characters.
fn snippet(line: &str, range: Range<usize>) -> (String, Range<usize>) {
    let left = &line[..range.start];
    let start = left.char_indices().rev().nth(23).map_or(0, |(i, _)| i);
    let prefix = left[start..].trim_start();
    let mut preview = if start == 0 {
        String::new()
    } else {
        "…".into()
    };
    preview.push_str(prefix);
    let mark = preview.len();
    let tail = &line[range.start..];
    let end = tail.char_indices().nth(108).map_or(tail.len(), |(i, _)| i);
    preview.push_str(&tail[..end]);
    if end < tail.len() {
        preview.push('…');
    }
    (preview, mark..mark + range.len().min(end))
}

fn find_in_book(
    items: &mut Vec<Match>,
    path: &Path,
    label: &str,
    book: &Book,
    pattern: &Regex,
    token: &Weak<()>,
) -> bool {
    for (cell, c) in book.cells.iter().enumerate() {
        let mut offset = 0;
        for (n, raw) in c.source().split_inclusive('\n').enumerate() {
            if token.strong_count() == 0 {
                return false;
            }
            let line = raw.trim_end_matches(['\n', '\r']);
            let mut column = 1;
            let mut previous = 0;
            for m in pattern.find_iter(line).filter(|m| !m.is_empty()) {
                if items.len() == LIMIT {
                    return false;
                }
                column += line[previous..m.start()].chars().count();
                previous = m.start();
                let (preview, highlight) = snippet(line, m.range());
                let mut position = format!("{}:{}", n + 1, column);
                if files::notebook(path) {
                    position = format!("Cell {}  ·  {position}", cell + 1);
                }
                items.push(Match {
                    path: path.to_owned(),
                    label: label.to_owned(),
                    preview,
                    highlights: vec![highlight],
                    location: Some(Location {
                        cell,
                        range: offset + m.start()..offset + m.end(),
                        text: m.as_str().to_owned(),
                        position,
                    }),
                });
            }
            offset += raw.len();
        }
    }
    true
}

fn workspace(
    roots: &[PathBuf],
    hidden: bool,
    open: &HashMap<PathBuf, Book>,
    pattern: &Regex,
    token: &Weak<()>,
) -> Results {
    let mut items = Vec::new();
    let mut bytes = 0;
    let limited = scan(roots, hidden, |path, label| {
        if token.strong_count() == 0 {
            return false;
        }
        let Ok(meta) = path.metadata() else {
            return true;
        };
        if meta.len() > 4 * 1024 * 1024 || !meta.is_file() {
            return true;
        }
        bytes += meta.len();
        if bytes > 96 * 1024 * 1024 {
            return false;
        }
        if let Some(book) = open.get(&path) {
            find_in_book(&mut items, &path, &label, book, pattern, token)
        } else if let Ok((book, _)) = files::read_document(&path) {
            find_in_book(&mut items, &path, &label, &book, pattern, token)
        } else {
            true
        }
    });
    Results { items, limited }
}

#[derive(Default)]
struct Paths {
    entries: Vec<(PathBuf, String)>,
    limited: bool,
}

fn rank(path: &str, query: &str) -> Option<(usize, usize)> {
    let name = path.rsplit('/').next()?;
    let score = if query.is_empty() || name == query {
        0
    } else if name.starts_with(query) {
        1
    } else if name.contains(query) {
        2
    } else if path.contains(query) {
        3
    } else {
        let matches = |s: &str| {
            let mut chars = s.chars();
            query.chars().all(|ch| chars.any(|c| c == ch))
        };
        if matches(name) {
            4
        } else if matches(path) {
            5
        } else {
            return None;
        }
    };
    Some((score, path.len()))
}

impl Paths {
    fn load(roots: &[PathBuf], hidden: bool) -> Self {
        let mut entries = Vec::new();
        let limited = scan(roots, hidden, |p, name| {
            entries.push((p, name));
            true
        });
        Self { entries, limited }
    }

    fn filter(&self, query: &str, recent: &[PathBuf]) -> Results {
        let query = query.to_lowercase();
        let mut ranked = self
            .entries
            .iter()
            .filter_map(|(path, label)| {
                let score = rank(&label.to_lowercase(), &query)?;
                let order = recent.iter().position(|p| p == path).unwrap_or(usize::MAX);
                Some((score.0, order, score.1, label, path))
            })
            .collect::<Vec<_>>();
        ranked.sort_unstable();
        let limited = self.limited || ranked.len() > LIMIT;
        let items = ranked
            .into_iter()
            .take(LIMIT)
            .map(|(_, _, _, label, path)| {
                let preview = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let mut chars = query.chars().peekable();
                let mut highlights = vec![];
                for (i, ch) in preview.char_indices() {
                    if chars
                        .peek()
                        .is_some_and(|&c| ch.to_lowercase().next() == Some(c))
                    {
                        highlights.push(i..i + ch.len_utf8());
                        chars.next();
                    }
                }
                if chars.peek().is_some() {
                    highlights.clear();
                }
                Match {
                    path: path.clone(),
                    label: label.clone(),
                    preview,
                    highlights,
                    location: None,
                }
            })
            .collect();
        Results { items, limited }
    }
}

pub struct Search {
    pub results: Vec<Match>,
    pub scroll: UniformListScrollHandle,
    filters: Filters,
    paths: Arc<OnceLock<Paths>>,
    token: Arc<()>,
    busy: bool,
    limited: bool,
    error: Option<String>,
}

impl Axon {
    pub fn open_search(&mut self, kind: &str, w: &mut Window, cx: &mut Context<Self>) {
        let mut query = String::new();
        let mut filters = Filters::default();
        let mut paths = Arc::default();
        if let Some(d) = &self.dialog
            && let Some(search) = &d.search
        {
            query = d.field.read(cx).value().to_string();
            filters = search.filters;
            paths = search.paths.clone();
        } else if kind != "Quick open" {
            let tab = self.tab();
            if let Some(cell) = tab.book.cells.get(tab.current)
                && let Some(editor) = tab.editors.get(&cell.key)
            {
                let editor = editor.read(cx);
                if editor.selected_range().len() <= 256 {
                    let text = editor.selected_text().to_string();
                    if !text.contains('\n') {
                        query = text;
                    }
                }
            }
        }
        self.prompt(kind, vec![], &query, w, cx);
        self.dialog.as_mut().unwrap().search = Some(Search {
            results: vec![],
            scroll: UniformListScrollHandle::new(),
            filters,
            paths,
            token: Arc::new(()),
            busy: false,
            limited: false,
            error: None,
        });
        self.refresh_search(cx);
    }

    pub fn refresh_search(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.dialog else { return };
        let Some(search) = &mut d.search else { return };
        let query = d.field.read(cx).value().to_string();
        let kind = d.kind.clone();
        d.index = 0;
        search.scroll = UniformListScrollHandle::new();
        search.token = Arc::new(());
        let token = Arc::downgrade(&search.token);
        search.results.clear();
        search.error = None;
        search.limited = false;
        search.busy = kind == "Quick open" || !query.is_empty();
        cx.notify();
        if !search.busy {
            return;
        }
        let filters = search.filters;
        let paths = search.paths.clone();
        let roots = self.project.roots.clone();
        let hidden = self.settings.hidden;
        let recent = self.session.recent.clone();
        let current = (kind == "Find").then(|| {
            let t = self.tab();
            (
                t.path.clone().unwrap_or_else(|| t.snapshot.clone()),
                t.title(),
                t.book.clone(),
            )
        });
        let open = self
            .tabs
            .iter()
            .filter(|_| kind == "Search in files")
            .filter_map(|t| Some((t.path.clone()?, t.book.clone())))
            .collect();
        cx.spawn(async move |weak, cx| {
            if kind == "Search in files" {
                cx.background_executor()
                    .timer(Duration::from_millis(145))
                    .await;
            }
            if token.strong_count() == 0 {
                return;
            }
            let check = token.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if kind == "Quick open" {
                        return Ok(paths
                            .get_or_init(|| Paths::load(&roots, hidden))
                            .filter(&query, &recent));
                    }
                    let pattern = filters.compile(&query)?;
                    if let Some((path, title, book)) = current {
                        let mut items = vec![];
                        let limited =
                            !find_in_book(&mut items, &path, &title, &book, &pattern, &check);
                        Ok(Results { items, limited })
                    } else {
                        Ok(workspace(&roots, hidden, &open, &pattern, &check))
                    }
                })
                .await;
            let _ = weak.update(cx, |s, cx| {
                let Some(search) = s.dialog.as_mut().and_then(|d| d.search.as_mut()) else {
                    return;
                };
                if !Weak::ptr_eq(&token, &Arc::downgrade(&search.token)) {
                    return;
                }
                search.busy = false;
                match result {
                    Ok(data) => {
                        search.results = data.items;
                        search.limited = data.limited;
                    }
                    Err(err) => search.error = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_search_result(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.dialog else { return };
        let Some(hit) = d
            .search
            .as_ref()
            .and_then(|s| s.results.get(index))
            .cloned()
        else {
            return;
        };
        let local = d.kind == "Find";
        self.dialog = None;
        self.focus.focus(w, cx);
        self.project.pending = None;
        if local {
            self.reveal_match(&hit, w, cx);
        } else {
            let path = hit.path.clone();
            if hit.location.is_some() {
                self.project.pending = Some(hit);
            }
            self.open(path, cx);
        }
        cx.notify();
    }

    pub fn reveal_match(&mut self, hit: &Match, w: &mut Window, cx: &mut Context<Self>) {
        let Some(loc) = &hit.location else { return };
        let tab = self.tab();
        if tab.path.as_ref().unwrap_or(&tab.snapshot) != &hit.path
            || !tab
                .book
                .cells
                .get(loc.cell)
                .is_some_and(|c| c.source().get(loc.range.clone()) == Some(&loc.text))
        {
            self.message = "Source changed. Search again to locate this match.".into();
            return;
        }
        self.current().jump(loc.cell);
        self.action("Edit", w, cx);
        if let Some(editor) = self.editor(w, cx) {
            editor.update(cx, |e, cx| e.set_selected_range(loc.range.clone(), cx));
        }
    }
}
