//! What both detailed readers do with the runs they meet: bookmarks, comments and changes are
//! ranges in the files and belong to the runs they cover in the model.

use std::collections::HashMap;

use crate::text::{Change, Run};

struct Open {
    name: String,
    /// Whether a run has been put inside it.
    used: bool,
}

#[derive(Default)]
pub(crate) struct Flow {
    bookmarks: Vec<Open>,
    comments: Vec<Open>,
    /// Who and when, innermost last.
    pub inserted: Vec<(String, String)>,
    pub deleted: Vec<(String, String)>,
    pub changes: Vec<Change>,
    /// Empty runs for ranges that ended between paragraphs.
    waiting: Vec<Run>,
    ids: HashMap<(bool, String, String), String>,
}

impl Flow {
    pub fn open_bookmark(&mut self, name: &str) {
        self.bookmarks.push(Open {
            name: name.to_owned(),
            used: false,
        });
    }

    pub fn open_comment(&mut self, id: &str) {
        if !self.comments.iter().any(|c| c.name == id) {
            self.comments.push(Open {
                name: id.to_owned(),
                used: false,
            });
        }
    }

    pub fn close_bookmark(&mut self, name: &str, runs: Option<&mut Vec<Run>>) {
        if let Some(at) = self.bookmarks.iter().position(|b| b.name == name) {
            if !self.bookmarks[at].used {
                self.mark(runs);
            }
            self.bookmarks.remove(at);
        }
    }

    pub fn close_comment(&mut self, id: &str, runs: Option<&mut Vec<Run>>) {
        if let Some(at) = self.comments.iter().position(|b| b.name == id) {
            if !self.comments[at].used {
                self.mark(runs);
            }
            self.comments.remove(at);
        }
    }

    /// An empty run that holds the open ranges.
    fn mark(&mut self, runs: Option<&mut Vec<Run>>) {
        let mut run = Run::default();
        self.cover(&mut run);
        match runs {
            Some(runs) => runs.push(run),
            None => self.waiting.push(run),
        }
    }

    fn cover(&mut self, run: &mut Run) {
        run.bookmarks = self.bookmarks.iter().map(|b| b.name.clone()).collect();
        run.comments = self.comments.iter().map(|b| b.name.clone()).collect();
        for open in self.bookmarks.iter_mut().chain(&mut self.comments) {
            open.used = true;
        }
        run.inserted = self.change(true);
        run.deleted = self.change(false);
    }

    /// The change that is open here, or "".
    pub fn change(&mut self, inserted: bool) -> String {
        let open = if inserted {
            self.inserted.last()
        } else {
            self.deleted.last()
        };
        match open {
            Some((author, date)) => {
                let (author, date) = (author.clone(), date.clone());
                self.change_by(inserted, &author, &date)
            }
            None => String::new(),
        }
    }

    pub fn change_by(&mut self, inserted: bool, author: &str, date: &str) -> String {
        let key = (inserted, author.to_owned(), date.to_owned());
        if let Some(id) = self.ids.get(&key) {
            return id.clone();
        }
        // The model numbers them again; here one person at one time is one change.
        let id = format!("{}{}", if inserted { "i" } else { "d" }, self.ids.len());
        self.ids.insert(key, id.clone());
        self.changes.push(Change {
            id: id.clone(),
            kind: if inserted { "insert" } else { "delete" }.to_owned(),
            author: author.to_owned(),
            date: date.to_owned(),
        });
        id
    }

    pub fn start(&mut self, runs: &mut Vec<Run>) {
        runs.append(&mut self.waiting);
    }

    pub fn push(&mut self, runs: &mut Vec<Run>, mut run: Run) {
        if run.kind == "text" && run.text.is_empty() {
            return;
        }
        self.cover(&mut run);
        runs.push(run);
    }

    /// Ranges that never end cover what they covered; ones that covered nothing are left out.
    pub fn end_story(&mut self, last: Option<&mut Vec<Run>>) {
        self.bookmarks.clear();
        self.comments.clear();
        self.inserted.clear();
        self.deleted.clear();
        if let Some(runs) = last {
            runs.append(&mut self.waiting);
        }
        self.waiting.clear();
    }
}
