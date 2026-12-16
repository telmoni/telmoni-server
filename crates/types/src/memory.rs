//! A memory as one person's machines share it through a workspace. What the
//! CLI keeps beside it on the machine alone, the chat it was saved in and the
//! developer's own words, has no field here: a change naming one is refused.

use serde::{Deserialize, Serialize};

pub use crate::name::LABEL_LEN;

use crate::{
    Error, MemoryId, RequestId,
    name::{label, line},
};

/// The most characters a fact, or its reason, may hold.
pub const FACT_LEN: usize = 500;
/// The most paths, clients or models one memory may name.
pub const LIST_LEN: usize = 20;

names! {
    /// Whose agents a memory is for.
    pub enum Audience {
        /// Its author's alone.
        Personal = "personal",
        /// Every member's once its owner or an admin accepts it; until then
        /// its author's and its reviewers' alone to see.
        Team = "team",
    }
}

names! {
    /// What a memory is.
    pub enum Kind {
        /// How the developer wants things done.
        Preference = "preference",
        /// A mistake not to make again.
        Correction = "correction",
        /// Something settled, and why.
        Decision = "decision",
        /// Where something is.
        Pointer = "pointer",
    }
}

names! {
    /// Where a memory stands.
    pub enum State {
        /// Waiting for a yes before any agent is given it.
        Proposed = "proposed",
        Active = "active",
        /// It names something no longer there; no agent is given it.
        Stale = "stale",
        /// Withdrawn, and kept so that every machine learns it was.
        Retired = "retired",
    }
}

names! {
    /// What a review of a proposal for the team came to.
    pub enum Outcome {
        /// Accepted, as proposed or as its reviewer edited it.
        Accepted = "accepted",
        /// Declined: no agent but its author's is given it.
        Declined = "declined",
    }
}

/// Where a memory applies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "in", rename_all = "lowercase", deny_unknown_fields)]
pub enum Scope {
    Everywhere,
    /// One repository, by its label.
    Project {
        repository: String,
    },
    /// Paths within one repository, relative to it.
    Paths {
        repository: String,
        paths: Vec<String>,
    },
}

/// Who wrote a memory, as far as that is shared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "lowercase", deny_unknown_fields)]
pub enum Source {
    Developer,
    /// An agent, by its client and, when known, its model.
    Agent {
        client: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
}

/// What one version of a memory says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Memory {
    pub fact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub kind: Kind,
    pub scope: Scope,
    /// Only these clients' sessions are given it; none limits nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<String>,
    /// Only sessions on these models are given it; none limits nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    pub state: State,
    pub source: Source,
}

/// One change to a memory, as a machine sends it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub id: MemoryId,
    /// The change's own id: sent again after a lost reply, it is the same
    /// change.
    pub change: RequestId,
    /// The version it was made from; 0 for a new memory.
    pub base: i64,
    pub audience: Audience,
    pub memory: Memory,
}

/// One version of a memory, as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Version {
    pub version: i64,
    /// The version it was made from; 0 for the first.
    pub base: i64,
    pub written_at: String,
    /// The console credits the reviewer who supplied this version's wording.
    #[serde(skip)]
    pub edited_by: Option<String>,
    pub memory: Memory,
}

/// A memory as a person's machines read it. To its author: its newest
/// version and, while edits made from one version on two machines both stand,
/// the others since that version, newest first; a change from the newest
/// version settles them. To another member, a team memory as accepted: the
/// accepted version alone, or its retirement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct View {
    pub id: MemoryId,
    pub audience: Audience,
    pub head: Version,
    pub rivals: Vec<Version>,
    /// The approved version still in force while its author sees a later proposal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published: Option<Version>,
    /// The proposer, by their name at publication or their current name before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposer: Option<String>,
    /// A team memory's review: to its author the newest, to anyone else the
    /// one that accepted what they are given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
}

/// How one proposal for the team was reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Review {
    /// The version proposed.
    pub proposal: i64,
    pub outcome: Outcome,
    /// The version its acceptance made, in the words accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted: Option<i64>,
    /// Who reviewed it, by the name they went by then.
    pub reviewer: String,
    pub reviewed_at: String,
}

/// A proposal for the team as whoever reviews it reads it: one version of a
/// team memory, and never a later one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub id: MemoryId,
    /// Who proposed it, by the name they go by now.
    pub proposer: String,
    /// The version proposed.
    pub proposed: Version,
    pub standing: Standing,
    /// A later version of its memory that waits for review now.
    pub waiting: Option<i64>,
}

/// Where a proposal for the team stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// Waiting for its review. `approved` is what the team is given now,
    /// which accepting it replaces.
    Waiting { approved: Option<Version> },
    /// Reviewed, and its outcome stands. `accepted` is the version its
    /// acceptance made, in the words accepted.
    Reviewed {
        review: Review,
        accepted: Option<Version>,
    },
    /// Never reviewed: its proposer wrote other words in its place.
    Superseded,
    /// Never reviewed: its proposer withdrew it, retiring the memory.
    Withdrawn,
}

/// What a review came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reviewed {
    pub review: Review,
    /// Sent before: nothing more was stored or recorded.
    pub replayed: bool,
}

/// What a change came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Written {
    /// The version the change made, the first time it was sent.
    pub version: i64,
    /// Sent before: nothing more was stored or recorded.
    pub replayed: bool,
    pub memory: View,
}

impl Change {
    /// Whether it may be stored ([`Memory::check`]).
    /// A team memory is sent only as a proposal or its retirement: only a
    /// review makes it any agent's but its author's.
    pub fn check(&self) -> Result<(), Error> {
        if self.base < 0 {
            return Err(Error::Invalid("A base version is 0 or more.".into()));
        }
        if self.audience == Audience::Team
            && !matches!(self.memory.state, State::Proposed | State::Retired)
        {
            return Err(Error::Invalid(
                "A team memory waits for review before any agent is given it.".into(),
            ));
        }
        self.memory.check(self.audience)
    }
}

impl Memory {
    /// Whether it may be stored: each text and list within bounds, and a team
    /// memory in one repository.
    pub fn check(&self, audience: Audience) -> Result<(), Error> {
        line("A fact", &self.fact, FACT_LEN)?;
        if let Some(reason) = &self.reason {
            line("A reason", reason, FACT_LEN)?;
        }
        match &self.scope {
            Scope::Everywhere => {}
            Scope::Project { repository } => label("A repository's label", repository)?,
            Scope::Paths { repository, paths } => {
                label("A repository's label", repository)?;
                if paths.is_empty() {
                    return Err(Error::Invalid("Name at least one path.".into()));
                }
                labels("A path", paths)?;
                if !paths.iter().all(|path| within(path)) {
                    return Err(Error::Invalid(
                        "A path is relative to its repository and stays inside it.".into(),
                    ));
                }
            }
        }
        labels("A client's name", &self.clients)?;
        labels("A model's name", &self.models)?;
        if let Source::Agent { client, model } = &self.source {
            label("A client's name", client)?;
            if let Some(model) = model {
                label("A model's name", model)?;
            }
        }
        if audience == Audience::Team && self.scope == Scope::Everywhere {
            return Err(Error::Invalid(
                "A team memory belongs to one repository.".into(),
            ));
        }
        Ok(())
    }
}

/// A list of labels: each one a [`line`], at most [`LIST_LEN`], none twice.
fn labels(what: &str, items: &[String]) -> Result<(), Error> {
    if items.len() > LIST_LEN {
        return Err(Error::Invalid(format!(
            "Name at most {LIST_LEN} of each list."
        )));
    }
    for (n, item) in items.iter().enumerate() {
        label(what, item)?;
        if items[..n].contains(item) {
            return Err(Error::Invalid(format!("{what} is listed twice.")));
        }
    }
    Ok(())
}

/// Relative to the repository and inside it: a path from the root of the
/// machine would also say whose machine it is.
fn within(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    !(path.starts_with(['/', '\\', '~'])
        || drive
        || path.split(['/', '\\']).any(|segment| segment == ".."))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A personal memory, as its author's second machine sends an edit of
    /// it: shared provenance is the source, by the developer here.
    fn personal() -> Change {
        Change {
            id: MemoryId::generate(),
            change: RequestId::generate(),
            base: 1,
            audience: Audience::Personal,
            memory: Memory {
                fact: "Run the tests with `cargo xtask check`.".into(),
                reason: Some("It starts the database the tests need.".into()),
                kind: Kind::Pointer,
                scope: Scope::Project {
                    repository: "acme/api".into(),
                },
                clients: Vec::new(),
                models: Vec::new(),
                state: State::Active,
                source: Source::Developer,
            },
        }
    }

    /// A team memory an agent proposed: shared provenance names its client
    /// and model, and it waits for review.
    fn proposed_for_the_team() -> Change {
        Change {
            id: MemoryId::generate(),
            change: RequestId::generate(),
            base: 0,
            audience: Audience::Team,
            memory: Memory {
                fact: "Migrations edit the creating file until 0.1.0.".into(),
                reason: None,
                kind: Kind::Decision,
                scope: Scope::Paths {
                    repository: "acme/api".into(),
                    paths: vec!["migrations/".into()],
                },
                clients: vec!["claude".into()],
                models: Vec::new(),
                state: State::Proposed,
                source: Source::Agent {
                    client: "claude".into(),
                    model: Some("opus".into()),
                },
            },
        }
    }

    #[test]
    fn a_personal_memory_and_a_proposal_for_the_team_may_be_stored() {
        assert_eq!(personal().check(), Ok(()));
        assert_eq!(proposed_for_the_team().check(), Ok(()));
        let mut full = personal();
        full.memory.fact = "é".repeat(FACT_LEN);
        full.memory.models = (0..LIST_LEN).map(|n| format!("m{n}")).collect();
        full.memory.scope = Scope::Project {
            repository: "é".repeat(LABEL_LEN),
        };
        assert_eq!(full.check(), Ok(()));
    }

    /// Each text and list is bounded, a path stays inside its repository,
    /// and a team memory is one repository's and waits for review.
    #[test]
    fn what_a_memory_may_hold_is_bounded() {
        let refused = |change: &Change| matches!(change.check(), Err(Error::Invalid(_)));
        let mut each: Vec<Change> = Vec::new();
        let mut with = |edit: &dyn Fn(&mut Change)| {
            let mut change = personal();
            edit(&mut change);
            each.push(change);
        };
        with(&|c| c.base = -1);
        with(&|c| c.memory.fact = " \u{200b}".into());
        with(&|c| c.memory.fact = "x".repeat(FACT_LEN + 1));
        with(&|c| c.memory.fact = "two\nlines".into());
        with(&|c| c.memory.fact = "turned \u{202e}around".into());
        with(&|c| c.memory.reason = Some(String::new()));
        with(&|c| c.memory.clients = vec!["claude".into(), "claude".into()]);
        with(&|c| c.memory.models = (0..=LIST_LEN).map(|n| format!("m{n}")).collect());
        with(&|c| {
            c.memory.scope = Scope::Project {
                repository: "r".repeat(LABEL_LEN + 1),
            };
        });
        for path in [
            "/home/ada/api",
            "~/api",
            "C:\\api",
            "src/../../etc",
            "..",
            "",
        ] {
            with(&|c| {
                c.memory.scope = Scope::Paths {
                    repository: "acme/api".into(),
                    paths: vec![path.into()],
                };
            });
        }
        with(&|c| {
            c.memory.scope = Scope::Paths {
                repository: "acme/api".into(),
                paths: Vec::new(),
            };
        });
        with(&|c| {
            c.memory.source = Source::Agent {
                client: String::new(),
                model: None,
            };
        });
        with(&|c| {
            c.audience = Audience::Team;
            c.memory.state = State::Proposed;
            c.memory.scope = Scope::Everywhere;
        });
        for state in [State::Active, State::Stale] {
            with(&|c| {
                c.audience = Audience::Team;
                c.memory.state = state;
            });
        }
        for change in &each {
            assert!(refused(change), "{change:?}");
        }
        let mut withdrawn = proposed_for_the_team();
        withdrawn.memory.state = State::Retired;
        assert_eq!(withdrawn.check(), Ok(()));
        // A review's acceptance stores what no machine may send.
        let mut accepted = proposed_for_the_team().memory;
        accepted.state = State::Active;
        assert_eq!(accepted.check(Audience::Team), Ok(()));
        accepted.scope = Scope::Everywhere;
        assert!(accepted.check(Audience::Team).is_err());
        let mut nested = personal();
        nested.memory.scope = Scope::Paths {
            repository: "acme/api".into(),
            paths: vec!["src/db..old/x".into(), ".github".into()],
        };
        assert_eq!(nested.check(), Ok(()));
    }
}
