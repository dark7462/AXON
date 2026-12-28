//! Infer the default Lens view without starting Python or reading cell outputs.
use super::Tab;
use std::sync::LazyLock;
use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

fn uses_sklearn(source: &str) -> bool {
    if !source.contains("sklearn") {
        return false;
    }

    // Only match a root module, never a string, comment, alias or submodule
    // of a different package. Parse cells independently during incomplete edits.
    static QUERY: LazyLock<Query> = LazyLock::new(|| {
        Query::new(
            &tree_sitter_python::LANGUAGE.into(),
            r#"([
                (import_statement name: (dotted_name . (identifier) @root))
                (import_statement name: (aliased_import name: (dotted_name . (identifier) @root)))
                (import_from_statement module_name: (dotted_name . (identifier) @root))
                (attribute object: (identifier) @root)
            ] (#eq? @root "sklearn"))"#,
        )
        .expect("valid Python Lens query")
    });
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .expect("compatible Python grammar");
    let Some(tree) = parser.parse(source, None) else {
        return false;
    };
    QueryCursor::new()
        .matches(&QUERY, tree.root_node(), source.as_bytes())
        .next()
        .is_some()
}

impl Tab {
    pub fn prefers_sklearn(&self) -> bool {
        !self.sklearn_cells.is_empty()
    }

    // Typing only needs to recheck the edited cell. Rebuild the set after
    // structural changes, including undo, paste and cell type conversion.
    pub fn refresh_lens_source(&mut self, edited: Option<usize>) {
        let previous = self.prefers_sklearn();
        let cells = if let Some(index) = edited {
            let cell = &self.book.cells[index];
            self.sklearn_cells.remove(&cell.key);
            std::slice::from_ref(cell)
        } else {
            self.sklearn_cells.clear();
            self.book.cells.as_slice()
        };
        self.sklearn_cells.extend(
            cells
                .iter()
                .filter(|cell| cell.kind() == "code" && uses_sklearn(&cell.source()))
                .map(|cell| cell.key.clone()),
        );
        // Keep explicit inspections, diagnostics and playback on unrelated edits.
        if previous != self.prefers_sklearn() {
            self.lens.playing = false;
            self.lens.before_ml = None;
            self.lens.page = if self.prefers_sklearn() {
                6
            } else {
                self.lens.network_tab()
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::uses_sklearn;
    use crate::{Book, Cell, Folds, Tab, json};

    #[test]
    fn recognizes_python_module_references() {
        for code in [
            "import sklearn",
            "import numpy, sklearn as sk",
            "import sklearn.metrics as metrics",
            "from sklearn import datasets",
            "from sklearn.model_selection import (\n train_test_split as split,\n)",
            "try:\n    import sklearn\nexcept ImportError:\n    pass",
            "import torch; from sklearn.metrics import accuracy_score",
            "model = sklearn.linear_model.LogisticRegression()",
            "from sklearn import svm\nunfinished = (",
        ] {
            assert!(uses_sklearn(code), "{code}");
        }
        for code in [
            "import torch, numpy",
            "# import sklearn",
            "print('sklearn.fit()')",
            "doc = \"\"\"\nfrom sklearn import svm\n\"\"\"",
            "from vendor import sklearn",
            "import foo as sklearn",
            "import sklearn_tools",
            "from .sklearn import local",
            "my.sklearn.fit()",
            "sklearn_version = 1",
        ] {
            assert!(!uses_sklearn(code), "{code}");
        }
    }

    #[test]
    fn notebook_defaults_follow_code_before_execution_and_after_reset() {
        let mut book = Book::default();
        book.cells = vec![
            Cell::new("markdown", "import sklearn"),
            Cell::new("raw", "import sklearn"),
            Cell::new("code", "import torch"),
        ];
        book.cells[2].output(json!({"output_type":"stream","text":"import sklearn"}));
        let mut tab = Tab::new(1, book, None, None, "python".into(), Folds::default());
        assert_eq!(tab.lens.page, 5);
        tab.book.cells[2].set("import torch, sklearn");
        tab.refresh_lens_source(Some(2));
        assert_eq!(tab.lens.page, 6);
        tab.lens.page = 3;
        tab.book.cells[2].set("import torch, sklearn\nx = 2");
        tab.refresh_lens_source(Some(2));
        assert_eq!(tab.lens.page, 3);
        tab.event(json!({"event":"reset"}));
        assert_eq!(tab.lens.page, 6);
        tab.checkpoint();
        tab.book.cells[2].convert("markdown");
        tab.refresh();
        assert_eq!(tab.lens.page, 5);
        tab.replay(false);
        assert_eq!(tab.lens.page, 6);
        tab.replay(true);
        assert_eq!(tab.lens.page, 5);
        assert!(tab.tx.is_none() && tab.queue.is_empty());
    }

    #[test]
    fn opens_unrun_ml_example_and_tracks_the_last_import() {
        let book = Book::parse(include_bytes!("../examples/classical_ml.ipynb")).unwrap();
        let mut tab = Tab::new(1, book, None, None, "python".into(), Folds::default());
        assert_eq!(tab.lens.page, 6);
        assert!(tab.tx.is_none() && tab.pid == 0);
        tab.book.cells[1].set("");
        tab.refresh_lens_source(Some(1));
        assert_eq!(tab.lens.page, 6);
        tab.book.cells.truncate(2);
        tab.refresh();
        assert_eq!(tab.lens.page, 5);
    }
}
