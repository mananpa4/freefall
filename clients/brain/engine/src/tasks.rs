//! The session's tasks and their notes, in memory (`freefall/tasks`).

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Active,
    Queued,
    Done,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Status::Active => "active",
            Status::Queued => "queued",
            Status::Done => "done",
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub id: i64,
    pub title: String,
    pub status: Status,
    pub notes: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Tasks(pub Vec<Task>);

impl Tasks {
    /// A new task; active when asked, or when no other is.
    pub fn add(&mut self, title: &str, activate: bool) -> (i64, Status) {
        let id = self.0.len() as i64 + 1;
        let status = if activate || self.active().is_none() {
            self.deactivate();
            Status::Active
        } else {
            Status::Queued
        };
        self.0.push(Task {
            id,
            title: title.into(),
            status,
            notes: vec![],
        });
        (id, status)
    }

    fn deactivate(&mut self) {
        for t in self.0.iter_mut().filter(|t| t.status == Status::Active) {
            t.status = Status::Queued;
        }
    }

    pub fn activate(&mut self, id: i64) -> bool {
        let found = self.get(id).is_some();
        if found {
            self.deactivate();
            self.get_mut(id).unwrap().status = Status::Active;
        }
        found
    }

    pub fn done(&mut self, id: i64) -> bool {
        self.get_mut(id).map(|t| t.status = Status::Done).is_some()
    }

    pub fn get(&self, id: i64) -> Option<&Task> {
        self.0.iter().find(|t| t.id == id)
    }

    fn get_mut(&mut self, id: i64) -> Option<&mut Task> {
        self.0.iter_mut().find(|t| t.id == id)
    }

    pub fn active(&self) -> Option<&Task> {
        self.0.iter().find(|t| t.status == Status::Active)
    }

    pub fn note(&mut self, id: Option<i64>, text: &str) {
        if let Some(t) = id.and_then(|id| self.get_mut(id)) {
            t.notes.push(text.into());
        }
    }

    /// The last ten notes of a task.
    pub fn notes(&self, id: i64) -> &[String] {
        let notes = self.get(id).map_or(&[][..], |t| &t.notes);
        &notes[notes.len().saturating_sub(10)..]
    }

    /// The tasks still open, for the planner.
    pub fn summary(&self) -> String {
        let open: Vec<String> = self
            .0
            .iter()
            .filter(|t| t.status != Status::Done)
            .map(|t| format!("#{} [{}] {}", t.id, t.status, t.title))
            .collect();
        if open.is_empty() {
            "none".into()
        } else {
            open.join("\n")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_task_is_active() {
        let mut t = Tasks::default();
        assert_eq!(t.summary(), "none");
        assert_eq!(t.add("a", false), (1, Status::Active));
        assert_eq!(t.add("b", false), (2, Status::Queued));
        assert!(t.activate(2) && !t.activate(9));
        assert_eq!(t.summary(), "#1 [queued] a\n#2 [active] b");
        t.note(Some(2), "x");
        t.note(None, "lost");
        assert!(t.done(2));
        assert_eq!(t.get(2).unwrap().notes, ["x"]);
        assert!(t.active().is_none());
    }
}
