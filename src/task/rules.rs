// `rules.rs` defines `CLAIM_RULES`, the conditions under which an agent may claim a task.
// `claim`, `claim_next`, and `list_ready` all read this table, so editing it changes claiming
// everywhere. A rejected claim reports the first rule it breaks.

use super::model::{Task, TaskStatus};

/// `Candidate` is the task and prerequisites a rule judges.
pub struct Candidate<'a> {
    pub task: &'a Task,
    pub prerequisites: &'a [Task],
}

/// `Rule` is one condition a task must meet to be claimable.
pub struct Rule {
    /// Completes "task X ..." when a claim breaks the rule.
    pub reason: &'static str,
    pub holds: fn(&Candidate) -> bool,
}

/// Every rule must hold for an agent to claim a task.
pub const CLAIM_RULES: [Rule; 4] = [
    Rule {
        reason: "is a milestone and waits for human sign-off",
        holds: |c| !c.task.is_milestone,
    },
    Rule {
        reason: "is already claimed",
        holds: |c| c.task.claimed_by.is_none(),
    },
    Rule {
        reason: "is not ready, and only ready tasks are claimable",
        holds: |c| c.task.status == TaskStatus::Ready,
    },
    Rule {
        reason: "waits on unfinished prerequisites",
        holds: |c| prerequisites_finished(c.prerequisites),
    },
];

/// Returns the first rule `candidate` breaks, or `None` when it is claimable.
pub fn broken_rule(candidate: &Candidate) -> Option<&'static Rule> {
    CLAIM_RULES.iter().find(|rule| !(rule.holds)(candidate))
}

/// Returns whether every prerequisite is done, or canceled and not a milestone. A canceled
/// milestone keeps blocking so a rejected sign-off never releases the work behind it.
pub fn prerequisites_finished(prerequisites: &[Task]) -> bool {
    prerequisites.iter().all(Task::is_finished)
}
