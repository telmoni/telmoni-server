//! An evaluation's record as it is shared through a workspace: the task's
//! label as the developer approved it, the kind of work, and how each run
//! did. The task itself, its prompt, the code and its diffs, and the judge's
//! reasons and key stay on the machine: they have no field here, and a record
//! naming one is refused.

use serde::{Deserialize, Serialize};

pub use crate::name::LABEL_LEN;
use crate::{Error, EvaluationId, name::label};

/// The most runs one record may hold.
pub const RUNS: usize = 20;
/// The highest score a judge may give.
pub const TOP_SCORE: f64 = 100.0;

names! {
    /// How a project's tests went, where they ran.
    pub enum Tests {
        Passed = "passed",
        Failed = "failed",
    }
}

names! {
    /// How a run ended.
    pub enum Ended {
        Finished = "finished",
        Failed = "failed",
        Stopped = "stopped",
    }
}

/// One evaluation: one task, run by each agent chosen, and what was kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evaluation {
    pub id: EvaluationId,
    /// The task, as the developer approved it to be named.
    pub label: String,
    /// The kind of work, as the developer labels it.
    pub kind: String,
    pub repository: String,
    /// The tests before any run; `None` when none ran.
    pub baseline: Option<Tests>,
    /// The task set that made it, by name.
    pub set: Option<String>,
    /// Run on a client version or model newly shipped.
    pub new_release: bool,
    /// Chosen with the runs' makers hidden.
    pub blind: bool,
    /// The developer's own judge, by name, when one scored the runs.
    pub judge: Option<String>,
    pub runs: Vec<Run>,
}

/// One run: what ran it, and each measure there was. `None` is "not
/// measured", never zero.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub client: String,
    pub client_version: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub effort: Option<String>,
    pub ended: Ended,
    pub tests: Option<Tests>,
    /// Files changed, and lines added and removed.
    pub files: Option<u32>,
    pub added: Option<u32>,
    pub removed: Option<u32>,
    /// How long its agent worked.
    pub seconds: Option<u32>,
    /// What its client reported using.
    pub tokens: Option<u32>,
    /// Permission requests it brought to the developer.
    pub requests: Option<u32>,
    /// The judge's score, from 0 to [`TOP_SCORE`].
    pub score: Option<f64>,
    /// The run the developer kept; none kept is every run false.
    pub kept: bool,
}

/// A record as the workspace holds it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Recorded {
    #[serde(flatten)]
    pub evaluation: Evaluation,
    pub recorded_at: String,
}

/// What a record's upload came to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Uploaded {
    /// Sent before: nothing more was stored or recorded.
    pub replayed: bool,
    pub evaluation: Recorded,
}

/// For one kind of work, how often each agent's run was kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindTally {
    pub kind: String,
    pub evaluations: i64,
    /// Those in which no run was kept.
    pub none_kept: i64,
    /// Most often kept first.
    pub agents: Vec<AgentTally>,
}

/// One agent, by client and model: the runs it made, and those kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTally {
    pub client: String,
    pub model: Option<String>,
    pub runs: i64,
    pub kept: i64,
}

impl Evaluation {
    /// Whether it may be stored: each text within bounds, one to [`RUNS`]
    /// runs, at most one kept, and a score only from a named judge.
    pub fn check(&self) -> Result<(), Error> {
        label("A task's label", &self.label)?;
        label("A kind of work", &self.kind)?;
        label("A repository's label", &self.repository)?;
        for (what, text) in [
            ("A task set's name", &self.set),
            ("A judge's name", &self.judge),
        ] {
            if let Some(text) = text {
                label(what, text)?;
            }
        }
        if !(1..=RUNS).contains(&self.runs.len()) {
            return Err(Error::Invalid(format!("A record holds 1 to {RUNS} runs.")));
        }
        if self.runs.iter().filter(|run| run.kept).count() > 1 {
            return Err(Error::Invalid("At most one run is kept.".into()));
        }
        for run in &self.runs {
            label("A client's name", &run.client)?;
            for (what, text) in [
                ("A client's version", &run.client_version),
                ("A model's name", &run.model),
                ("A mode", &run.mode),
                ("An effort", &run.effort),
            ] {
                if let Some(text) = text {
                    label(what, text)?;
                }
            }
            if let Some(score) = run.score {
                if self.judge.is_none() {
                    return Err(Error::Invalid(
                        "A score needs the judge that gave it.".into(),
                    ));
                }
                if !(0.0..=TOP_SCORE).contains(&score) {
                    return Err(Error::Invalid(format!("A score is from 0 to {TOP_SCORE}.")));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two models' runs of one task, the second kept, scored by a local
    /// judge; the first reported no use.
    fn record() -> Evaluation {
        let run = |model: &str, kept: bool| Run {
            client: "claude".into(),
            client_version: Some("2.1.3".into()),
            model: Some(model.into()),
            mode: None,
            effort: Some("high".into()),
            ended: Ended::Finished,
            tests: Some(if kept { Tests::Passed } else { Tests::Failed }),
            files: Some(2),
            added: Some(40),
            removed: Some(0),
            seconds: Some(95),
            tokens: kept.then_some(51_234),
            requests: Some(1),
            score: Some(if kept { 8.5 } else { 4.0 }),
            kept,
        };
        Evaluation {
            id: EvaluationId::generate(),
            label: "Retry uploads that time out".into(),
            kind: "bug fix".into(),
            repository: "acme/api".into(),
            baseline: Some(Tests::Failed),
            set: None,
            new_release: false,
            blind: true,
            judge: Some("local judge".into()),
            runs: vec![run("sonnet", false), run("opus", true)],
        }
    }

    #[test]
    fn a_record_with_two_runs_one_kept_may_be_stored() {
        assert_eq!(record().check(), Ok(()));
        let mut none_kept = record();
        for run in &mut none_kept.runs {
            run.kept = false;
        }
        assert_eq!(none_kept.check(), Ok(()));
        let mut full = record();
        full.label = "é".repeat(LABEL_LEN);
        full.runs[0].score = Some(TOP_SCORE);
        full.runs.resize(RUNS, full.runs[0].clone());
        assert_eq!(full.check(), Ok(()));
    }

    /// One kept at most, a score only beside its judge and within bounds,
    /// some runs but not too many, and labels that read as one line.
    #[test]
    fn what_a_record_may_hold_is_bounded() {
        let mut each: Vec<Evaluation> = Vec::new();
        let mut with = |edit: &dyn Fn(&mut Evaluation)| {
            let mut evaluation = record();
            edit(&mut evaluation);
            each.push(evaluation);
        };
        with(&|e| e.runs.iter_mut().for_each(|run| run.kept = true));
        with(&|e| e.judge = None);
        with(&|e| e.runs[0].score = Some(TOP_SCORE + 0.5));
        with(&|e| e.runs[0].score = Some(-1.0));
        with(&|e| e.runs.clear());
        with(&|e| e.runs = vec![e.runs[0].clone(); RUNS + 1]);
        with(&|e| e.label = "line one\nline two".into());
        with(&|e| e.label = "x".repeat(LABEL_LEN + 1));
        with(&|e| e.kind = " ".into());
        with(&|e| e.runs[1].model = Some(String::new()));
        for evaluation in &each {
            assert!(
                matches!(evaluation.check(), Err(Error::Invalid(_))),
                "{evaluation:?}"
            );
        }
    }
}
