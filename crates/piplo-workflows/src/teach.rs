use crate::{Draft, Scope};
use rusqlite::{Connection, TransactionBehavior, params};
use std::{io, path::Path, time::Duration};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    LatestTwo,
    LatencyAndAccuracy,
    Table,
    PreviewDraft,
}

impl Step {
    fn contract(self) -> (i64, &'static str, &'static str, &'static str) {
        match self {
            Self::LatestTwo => (
                1,
                "fresh approved report scope",
                "two unique latest dates",
                "stop on invalid, duplicate, or missing reports",
            ),
            Self::LatencyAndAccuracy => (
                2,
                "two selected reports",
                "latency and accuracy only",
                "stop if no selected reports",
            ),
            Self::Table => (
                3,
                "two selected reports",
                "table with source units and missing markers",
                "stop if no selected reports",
            ),
            Self::PreviewDraft => (
                4,
                "fresh approved output scope",
                "new draft path and reviewable diff",
                "stop before any write; require a new approval",
            ),
        }
    }
}

pub struct Recording<'a> {
    source: &'a Scope,
    output: &'a Scope,
    steps: Vec<Step>,
}

impl<'a> Recording<'a> {
    pub fn start(source: &'a Scope, output: &'a Scope) -> Self {
        Self {
            source,
            output,
            steps: Vec::new(),
        }
    }

    pub fn record(&mut self, step: Step) -> io::Result<()> {
        if self.steps.len() >= 4 || self.steps.contains(&step) {
            return Err(io::Error::other("duplicate or excessive semantic steps"));
        }
        self.steps.push(step);
        Ok(())
    }

    pub fn review(self, names: &[&str]) -> io::Result<(Workflow, Draft)> {
        let workflow = Workflow::new(self.steps)?;
        let draft = workflow.dry_run(self.source, self.output, names)?;
        Ok((workflow, draft))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Workflow(Vec<Step>);

impl Workflow {
    pub fn new(steps: Vec<Step>) -> io::Result<Self> {
        if !matches!(steps.as_slice(), [Step::LatestTwo, middle @ .., Step::PreviewDraft]
            if middle.len() <= 2 && middle.iter().all(|step| matches!(step, Step::LatencyAndAccuracy | Step::Table))
            && (middle.len() != 2 || middle[0] != middle[1]))
        {
            return Err(io::Error::other(
                "start with selection and end with draft review",
            ));
        }
        Ok(Self(steps))
    }

    pub fn steps(&self) -> &[Step] {
        &self.0
    }

    pub fn dry_run(&self, source: &Scope, output: &Scope, names: &[&str]) -> io::Result<Draft> {
        let mut comparison = source.compare(names)?;
        for step in &self.0 {
            match step {
                Step::LatencyAndAccuracy => comparison.focus_metrics(),
                Step::Table => comparison.make_table(),
                Step::LatestTwo | Step::PreviewDraft => (),
            }
        }
        output.prepare(source, comparison)
    }
}

pub struct Store(Connection);

fn db<T>(result: rusqlite::Result<T>) -> io::Result<T> {
    result.map_err(|_| io::Error::other("workflow store unavailable or invalid"))
}

fn valid_name(name: &str) -> io::Result<()> {
    if !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" -_".contains(&b))
    {
        Ok(())
    } else {
        Err(io::Error::other(
            "workflow names use 1–64 letters, digits, spaces, dashes or underscores",
        ))
    }
}

impl Store {
    pub fn open(path: &Path) -> io::Result<Self> {
        let connection = db(Connection::open(path))?;
        db(connection.busy_timeout(Duration::from_secs(2)))?;
        db(connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS teach_steps (
                name TEXT NOT NULL, version INTEGER NOT NULL, position INTEGER NOT NULL,
                opcode INTEGER NOT NULL, precondition TEXT NOT NULL, expected TEXT NOT NULL,
                stop_rule TEXT NOT NULL, PRIMARY KEY(name, version, position)
             ) STRICT;",
        ))?;
        Ok(Self(connection))
    }

    pub fn save(&mut self, name: &str, workflow: &Workflow) -> io::Result<i64> {
        valid_name(name)?;
        let tx = db(self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate))?;
        let version: i64 = db(tx.query_row(
            "SELECT COALESCE(MAX(version),0)+1 FROM teach_steps WHERE name=?1",
            [name],
            |row| row.get(0),
        ))?;
        for (position, step) in workflow.steps().iter().enumerate() {
            let (opcode, precondition, expected, stop_rule) = step.contract();
            db(tx.execute(
                "INSERT INTO teach_steps VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    name,
                    version,
                    position as i64,
                    opcode,
                    precondition,
                    expected,
                    stop_rule
                ],
            ))?;
        }
        db(tx.commit())?;
        Ok(version)
    }

    pub fn load(&self, name: &str) -> io::Result<Option<(i64, Workflow)>> {
        valid_name(name)?;
        let mut query = db(self.0.prepare("SELECT version, opcode, precondition, expected, stop_rule FROM teach_steps
            WHERE name=?1 AND version=(SELECT MAX(version) FROM teach_steps WHERE name=?1) ORDER BY position"))?;
        let mut rows = db(query.query([name]))?;
        let mut version = 0;
        let mut steps = Vec::new();
        while let Some(row) = db(rows.next())? {
            version = db(row.get(0))?;
            let opcode: i64 = db(row.get(1))?;
            let step = match opcode {
                1 => Step::LatestTwo,
                2 => Step::LatencyAndAccuracy,
                3 => Step::Table,
                4 => Step::PreviewDraft,
                _ => return Err(io::Error::other("unknown workflow step")),
            };
            let (_, pre, expected, stop) = step.contract();
            if (
                db(row.get_ref(2))?.as_str().ok(),
                db(row.get_ref(3))?.as_str().ok(),
                db(row.get_ref(4))?.as_str().ok(),
            ) != (Some(pre), Some(expected), Some(stop))
                || steps.len() >= 4
            {
                return Err(io::Error::other(
                    "workflow contract changed; review and re-teach",
                ));
            }
            steps.push(step);
        }
        if steps.is_empty() {
            Ok(None)
        } else {
            Ok(Some((version, Workflow::new(steps)?)))
        }
    }

    pub fn delete(&self, name: &str) -> io::Result<bool> {
        valid_name(name)?;
        db(self
            .0
            .execute("DELETE FROM teach_steps WHERE name=?1", [name]))
        .map(|removed| removed != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture;

    #[test]
    fn teach_versions_and_replays_with_fresh_scope_without_writing() {
        let root = fixture().unwrap();
        let path = root.path().join("teach.sqlite3");
        let source = Scope::open(root.path()).unwrap();
        let output_path = root.path().join("drafts");
        let output = Scope::open(&output_path).unwrap();
        let names = ["r-dec.txt", "r-nov.txt"];
        let mut teach = Recording::start(&source, &output);
        for step in [
            Step::LatestTwo,
            Step::LatencyAndAccuracy,
            Step::Table,
            Step::PreviewDraft,
        ] {
            teach.record(step).unwrap();
        }
        let (workflow, draft) = teach.review(&names).unwrap();
        assert!(!draft.content().contains("throughput"));
        let mut store = Store::open(&path).unwrap();
        assert_eq!(store.save("daily metrics", &workflow).unwrap(), 1);
        let edited = Workflow::new(vec![Step::LatestTwo, Step::Table, Step::PreviewDraft]).unwrap();
        assert_eq!(store.save("daily metrics", &edited).unwrap(), 2);
        drop(store);
        let reopened = Store::open(&path).unwrap();
        let (version, replay) = reopened.load("daily metrics").unwrap().unwrap();
        assert_eq!(version, 2);
        assert_eq!(replay, edited);
        let draft = replay
            .dry_run(&source, &output, &["r-oct.txt", "r-dec.txt"])
            .unwrap();
        assert!(draft.content().contains("| throughput |"));
        assert!(draft.content().contains("r-oct.txt"));
        assert_eq!(std::fs::read_dir(output_path).unwrap().count(), 0);
        assert!(reopened.delete("daily metrics").unwrap());
        assert!(reopened.load("daily metrics").unwrap().is_none());
    }
}
