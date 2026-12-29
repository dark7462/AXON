//! Live English diagnostics for the active file or notebook cell.
use super::*;
use component::input::RopeExt;
use std::sync::Mutex;
mod server;

const MAX_BYTES: usize = 512 * 1024;

struct Finding {
    diagnostic: lsp_types::Diagnostic,
    fixes: Vec<String>,
}

#[derive(Default)]
pub struct Harper {
    server: Arc<Mutex<Option<server::Server>>>,
    task: Option<Task<()>>,
    release: Option<Task<()>>,
    active: Option<(Entity<EditorState>, u64, &'static str)>,
    results: Vec<Finding>,
    actions: HashMap<String, (std::ops::Range<usize>, Option<String>)>,
    error: Option<String>,
    pending: bool,
}

impl Tab {
    fn writing_language(&self) -> Option<&'static str> {
        if !self.is_text() {
            return match self.book.cells.get(self.current)?.kind() {
                "markdown" if self.editing => Some("markdown"),
                "code" if self.editing => Some("python"),
                _ => None,
            };
        }
        if self.is_markdown() {
            return (self.markdown_mode != MarkdownMode::Preview).then_some("markdown");
        }
        let path = self.path.as_ref()?;
        match path.file_name()?.to_str()? {
            "COMMIT_EDITMSG" | "MERGE_MSG" => return Some("git-commit"),
            "CMakeLists.txt" => return Some("cmake"),
            _ => {}
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "py" | "pyi" => "python",
            "txt" => "plaintext",
            "rs" => "rust",
            "js" | "mjs" | "cjs" => "javascript",
            "jsx" => "javascriptreact",
            "ts" | "mts" | "cts" => "typescript",
            "tsx" => "typescriptreact",
            "adoc" | "asciidoc" => "asciidoc",
            "clj" | "cljs" => "clojure",
            "cmake" => "cmake",
            "cs" => "csharp",
            "daml" => "daml",
            "dart" => "dart",
            "ex" | "exs" => "elixir",
            "gleam" => "gleam",
            "groovy" => "groovy",
            "hs" => "haskell",
            "lhs" => "lhaskell",
            "hcl" => "hcl",
            "tf" => "terraform",
            "ink" => "ink",
            "kt" | "kts" => "kotlin",
            "lua" | "luau" => "lua",
            "nix" => "nix",
            "org" => "org",
            "php" => "php",
            "ps1" | "psm1" => "powershell",
            "r" => "r",
            "rmd" | "qmd" => "markdown",
            "scala" => "scala",
            "sol" => "solidity",
            "swift" => "swift",
            "zig" => "zig",
            "c" | "h" => "c",
            "cpp" | "cc" | "hpp" => "cpp",
            "html" | "htm" => "html",
            "toml" => "toml",
            "sh" | "bash" => "shellscript",
            "java" => "java",
            "go" => "go",
            "rb" => "ruby",
            "tex" => "latex",
            "typ" => "typst",
            _ => return None,
        })
    }
}

impl Axon {
    pub fn refresh_diagnostics(&self, editor: &Entity<EditorState>, cx: &mut Context<Self>) {
        let t = self.tab();
        let shapes = t
            .editors
            .iter()
            .find(|(_, e)| *e == editor)
            .and_then(|(key, _)| t.shape_errors.get(key));
        let writing = self
            .harper
            .active
            .as_ref()
            .is_some_and(|(e, _, _)| e == editor);
        editor.update(cx, |e, cx| {
            let text = e.text().clone();
            if let Some(set) = e.diagnostics_mut() {
                set.reset(&text);
                let mut all = shapes.cloned().unwrap_or_default();
                if writing {
                    all.extend(self.harper.results.iter().map(|i| i.diagnostic.clone()));
                }
                all.sort_by_key(|d| d.range.start);
                set.extend(all);
            }
            cx.notify();
        });
    }
    fn writing_target(&self) -> Option<(Entity<EditorState>, u64, &'static str)> {
        if !self.settings.harper {
            return None;
        }
        let t = self.tab();
        let cell = t.book.cells.get(t.current)?;
        Some((
            t.editors.get(&cell.key)?.clone(),
            t.rev,
            t.writing_language()?,
        ))
    }

    // Only the current source editor is analyzed. Dropping the previous task
    // cancels its debounce and prevents any late result reaching a new buffer.
    pub fn update_harper(&mut self, cx: &mut Context<Self>) {
        if !self.settings.harper && self.harper.release.take().is_some() {
            // Detach even a busy server. Its last outstanding check will drop it.
            let old = std::mem::take(&mut self.harper.server);
            cx.background_executor()
                .spawn(async move { drop(old) })
                .detach();
        }
        let target = self.writing_target();
        if self.harper.active == target {
            return;
        }
        let h = &mut self.harper;
        h.task = None;
        h.results.clear();
        h.actions.clear();
        h.error = None;
        h.pending = false;
        if let Some((old, _, _)) = h.active.take() {
            self.refresh_diagnostics(&old, cx);
            old.update(cx, |e, cx| e.clear_diagnostic_popover(cx));
        }
        let h = &mut self.harper;
        h.active = target.clone();
        let Some((editor, rev, language)) = target else {
            return;
        };
        if editor.read(cx).text().len() > MAX_BYTES {
            h.error = Some("Harper checks sources up to 512 KiB".into());
            return;
        }
        let server = h.server.clone();
        // Keep suggestions in the editor, but release the worker after inactivity.
        let idle_server = server.clone();
        let idle = cx.background_executor().timer(Duration::from_secs(120));
        h.release = Some(cx.background_executor().spawn(async move {
            idle.await;
            idle_server.lock().unwrap().take();
        }));
        h.pending = true;
        h.task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(450))
                .await;
            let source = editor.read_with(cx, |e, _| e.text().clone());
            let result = cx
                .background_executor()
                .spawn(async move {
                    let source = source.to_string();
                    if !has_prose(language, &source) {
                        return Ok(Vec::new());
                    }
                    let mut slot = server.lock().unwrap();
                    if slot.is_none() {
                        *slot = Some(server::Server::start()?);
                    }
                    let result = slot.as_mut().unwrap().check(language, &source);
                    if result.is_err() {
                        *slot = None
                    }
                    result
                })
                .await;
            let _ = weak.update(cx, |s, cx| {
                if s.writing_target() != Some((editor.clone(), rev, language)) {
                    return;
                }
                let h = &mut s.harper;
                h.pending = false;
                match result {
                    Ok(findings) => {
                        h.results = findings;
                        s.refresh_diagnostics(&editor, cx);
                    }
                    Err(err) => h.error = Some(err.to_string()),
                }
                cx.notify();
            });
        }));
    }

    pub fn harper_status(&self) -> Option<String> {
        let h = &self.harper;
        h.active.as_ref()?;
        Some(if h.pending {
            "Harper …".into()
        } else if h.error.is_some() {
            "Harper !".into()
        } else {
            format!("Harper  {}", h.results.len())
        })
    }

    pub fn harper_suggestions(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let h = &self.harper;
        if !self.settings.harper {
            self.message = "Enable Harper in Settings → Editor".into();
        } else if h.active.is_none() {
            self.message = "Select a supported source editor for Harper".into();
        } else if h.pending || h.active != self.writing_target() {
            self.message = "Harper is checking this editor".into();
        } else if let Some(error) = &h.error {
            self.message = error.clone();
        } else if h.results.is_empty() {
            self.message = "Harper found no issues".into();
        } else {
            let editor = &h.active.as_ref().unwrap().0;
            let pos = editor.read(cx).cursor_position();
            let mut choices = vec![];
            let mut actions = HashMap::new();
            for item in &h.results {
                let d = &item.diagnostic;
                let text = editor.read(cx).text();
                let range =
                    text.position_to_offset(&d.range.start)..text.position_to_offset(&d.range.end);
                let original = text.slice(range.clone()).to_string();
                let prefix = format!(
                    "{}:{}  {}",
                    d.range.start.line + 1,
                    d.range.start.character + 1,
                    original
                );
                let priority = !(d.range.start <= pos && pos <= d.range.end);
                for fix in &item.fixes {
                    let label = if fix.is_empty() { "Remove" } else { fix };
                    let label = format!("{prefix}  →  {label}   ·   {}", d.message);
                    actions.insert(label.clone(), (range.clone(), Some(fix.clone())));
                    choices.push((priority, label));
                }
                let label = format!("{prefix}   ·   {}", d.message);
                actions.insert(label.clone(), (range, None));
                choices.push((priority, label));
            }
            self.harper.actions = actions;
            choices.sort_by_key(|(priority, _)| *priority);
            self.prompt(
                "Harper suggestions",
                choices.into_iter().map(|(_, label)| label).collect(),
                "",
                w,
                cx,
            );
        }
    }

    pub fn apply_harper(&mut self, choice: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.harper.active != self.writing_target() {
            return;
        }
        let Some((editor, _, _)) = self.harper.active.clone() else {
            return;
        };
        let Some((range, fix)) = self.harper.actions.remove(choice) else {
            return;
        };
        self.current().editing = true;
        editor.update(cx, |e, cx| {
            e.focus(w, cx);
            e.set_selected_range(range, cx);
            if let Some(fix) = fix {
                e.replace_text_in_range(None, &fix, w, cx);
            }
        });
    }
}

// A conservative prefilter. Harper still parses comments and docstrings itself.
fn has_prose(language: &str, source: &str) -> bool {
    if source.trim().is_empty() {
        return false;
    }
    language != "python"
        || source.contains('#')
        || source.contains(r#"""""#)
        || source.contains("'''")
        || source
            .lines()
            .any(|line| line.trim_start().starts_with(['\'', '"']))
}

#[cfg(test)]
mod tests {
    use super::has_prose;
    #[test]
    fn skip_plain_code_without_losing_prose() {
        assert!(!has_prose("python", "x = 42\nprint(x)"));
        assert!(!has_prose("markdown", "  "));
        assert!(has_prose("python", "x = 1 # hello"));
        assert!(has_prose("python", "def f():\n    'A sentence.'"));
        assert!(has_prose("python", "r'''Docstring'''"));
        assert!(has_prose("markdown", "A sentence."));
    }
}
