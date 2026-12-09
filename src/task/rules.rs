// `rules.rs` defines the tables of conditions every task write must meet: `CLAIM_RULES`,
// `UPDATE_RULES`, `DELETE_RULES`, and `DEPENDENCY_RULES`. `TaskRepository` loads the subject
// and checks its table inside the write transaction, so editing a table changes that write
// everywhere. A rejected write reports the first rule it breaks.

use super::model::{Task, TaskStatus};

/// `Subject` names what a rule table judges. Subjects borrow the tasks a write loaded, so
/// `Of` takes that borrow's lifetime and one `const` table serves every write.
pub trait Subject {
    type Of<'a>;
}

/// `Rule` is one condition a subject must meet for a write to proceed.
pub struct Rule<S: Subject> {
    /// Completes "task X ..." when a write breaks the rule.
    pub reason: &'static str,
    pub holds: for<'a, 'b> fn(&'b S::Of<'a>) -> bool,
}

/// Returns the first rule in `rules` that `subject` breaks, or `None` when all hold.
pub fn broken_rule<'r, S: Subject>(
    rules: &'r [Rule<S>],
    subject: &S::Of<'_>,
) -> Option<&'r Rule<S>> {
    rules.iter().find(|rule| !(rule.holds)(subject))
}

/// Returns whether every prerequisite is done, or canceled and not a milestone. A canceled
/// milestone keeps blocking so a rejected sign-off never releases the work behind it.
pub fn prerequisites_finished(prerequisites: &[Task]) -> bool {
    prerequisites.iter().all(Task::is_finished)
}

/// `Claim` is the subject of `CLAIM_RULES`.
pub enum Claim {}

impl Subject for Claim {
    type Of<'a> = Candidate<'a>;
}

/// `Candidate` is a task an agent wants to claim, with its prerequisites.
pub struct Candidate<'a> {
    pub task: &'a Task,
    pub prerequisites: &'a [Task],
}

/// Every rule must hold for an agent to claim a task. Claims recover expired leases first,
/// so an active task here always has a live lease.
pub const CLAIM_RULES: [Rule<Claim>; 4] = [
    Rule {
        reason: "is a milestone and waits for human sign-off",
        holds: |c| !c.task.is_milestone,
    },
    Rule {
        reason: "is already claimed",
        holds: |c| c.task.status != TaskStatus::Active,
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

/// `Update` is the subject of `UPDATE_RULES`.
pub enum Update {}

impl Subject for Update {
    type Of<'a> = Transition<'a>;
}

/// `Transition` is an edit to a task: the stored row, the row the edit would write, and the
/// task's dependency edges.
pub struct Transition<'a> {
    pub before: &'a Task,
    pub after: &'a Task,
    pub prerequisites: &'a [Task],
    pub dependents: &'a [Task],
}

impl Transition<'_> {
    /// Returns whether the edit moves the task into `status`.
    pub fn enters(&self, status: TaskStatus) -> bool {
        self.after.status == status && self.before.status != status
    }

    /// Returns whether the edit makes a finished task block its dependents again.
    pub fn reopens(&self) -> bool {
        self.before.is_finished() && !self.after.is_finished()
    }
}

/// Every rule must hold for `update` to write a task.
pub const UPDATE_RULES: [Rule<Update>; 4] = [
    Rule {
        reason: "can only become active through claim",
        holds: |t| !t.enters(TaskStatus::Active),
    },
    Rule {
        // On a task that stays active its agent could complete a milestone, and on a canceled
        // task the flag decides whether dependents wait, so flipping it would release or
        // re-block them without a sign-off.
        reason: "cannot change its milestone flag while it stays active or ends up canceled",
        holds: |t| {
            t.before.is_milestone == t.after.is_milestone
                || !matches!(t.after.status, TaskStatus::Active | TaskStatus::Canceled)
        },
    },
    Rule {
        reason: "waits on unfinished prerequisites (or a canceled milestone)",
        holds: |t| !t.enters(TaskStatus::Done) || prerequisites_finished(t.prerequisites),
    },
    Rule {
        reason: "has dependents in progress (reopening it would leave them on unfinished work)",
        holds: |t| !t.reopens() || t.dependents.iter().all(|d| !d.status.is_in_progress()),
    },
];

/// `Delete` is the subject of `DELETE_RULES`.
pub enum Delete {}

impl Subject for Delete {
    type Of<'a> = Doomed<'a>;
}

/// `Doomed` is a task about to be deleted, with what still points at it.
pub struct Doomed<'a> {
    pub task: &'a Task,
    pub dependents: &'a [Task],
    pub subtask_count: usize,
}

/// Every rule must hold for `delete` to remove a task. Deleting cascades to dependency edges,
/// so an unfinished task with dependents would silently unblock them.
pub const DELETE_RULES: [Rule<Delete>; 3] = [
    Rule {
        reason: "is active (change its status first to end the lease)",
        holds: |d| d.task.status != TaskStatus::Active,
    },
    Rule {
        reason: "still has subtasks",
        holds: |d| d.subtask_count == 0,
    },
    Rule {
        reason: "has dependents waiting on it (remove those dependencies first)",
        holds: |d| d.task.is_finished() || d.dependents.is_empty(),
    },
];

/// `Dependency` is the subject of `DEPENDENCY_RULES`.
pub enum Dependency {}

impl Subject for Dependency {
    type Of<'a> = Edge<'a>;
}

/// `Edge` is a proposed dependency: `dependent` would wait on `prerequisite`.
pub struct Edge<'a> {
    pub dependent: &'a Task,
    pub prerequisite: &'a Task,
}

/// Every rule must hold for `add_dependency` to record an edge.
pub const DEPENDENCY_RULES: [Rule<Dependency>; 2] = [
    Rule {
        reason: "cannot depend on a canceled milestone, which never finishes",
        holds: |e| !(e.prerequisite.is_milestone && e.prerequisite.status == TaskStatus::Canceled),
    },
    Rule {
        reason: "has already started, so it cannot wait on unfinished work",
        holds: |e| e.prerequisite.is_finished() || !e.dependent.status.is_started(),
    },
];
