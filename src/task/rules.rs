// Claim rules: when an agent may pick up a task, as one table of plain Rust predicates.
// They are the only definition. `claim` and `claim_next` check them inside the write
// transaction that claims the task, so a task cannot change between check and claim,
// and `list_ready`, the board, and rejected-claim messages all read the same table.
//
// To change when agents can pick up work, edit `CLAIM_RULES`: add, remove, or reorder an
// entry. Order matters only for messages, since a rejected claim names the first rule it
// breaks. A rule that needs more context, such as the claiming agent, adds a field to
// `Candidate`.

use super::model::{Task, TaskStatus};

/// `Candidate` is what a rule judges: a task and its prerequisites.
pub struct Candidate<'a> {
    pub task: &'a Task,
    pub prerequisites: &'a [Task],
}

/// `Rule` is one condition a task must meet before an agent may claim it.
pub struct Rule {
    /// Why a task that breaks the rule is not claimable, completing "task X ...".
    pub reason: &'static str,
    pub holds: fn(&Candidate) -> bool,
}

/// The conditions under which an agent may claim a task. All must hold.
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
        reason: "is not todo, and only todo tasks are claimable",
        holds: |c| c.task.status == TaskStatus::Todo,
    },
    Rule {
        reason: "waits on unfinished prerequisites",
        holds: |c| prerequisites_finished(c.prerequisites),
    },
];

/// The first claim rule `candidate` breaks, or `None` when an agent may claim it.
pub fn broken_rule(candidate: &Candidate) -> Option<&'static Rule> {
    CLAIM_RULES.iter().find(|rule| !(rule.holds)(candidate))
}

/// Whether every prerequisite is finished: done, or canceled unless it is a milestone. A
/// canceled milestone keeps blocking, so rejecting a sign-off never releases the work
/// behind it. Claims and milestone sign-off both require it.
pub fn prerequisites_finished(prerequisites: &[Task]) -> bool {
    prerequisites.iter().all(Task::is_finished)
}
