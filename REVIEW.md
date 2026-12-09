# Architecture review (2026-12-09)

Combined findings from /code-review plus five area reviews (db, task, service, cli, tui).

## Architecture

- **Domain** (`task/model.rs`, `task/rules.rs`): pure. Every task write is checked against a
  declarative table: `CLAIM_RULES`, `UPDATE_RULES`, `DELETE_RULES`, `DEPENDENCY_RULES`, each a
  `[Rule<S: Subject>]` with a reason and a `holds` fn. `Task::apply` builds an edited row;
  `Task::lease_state` classifies a task against a lease.
- **Repository**: one aggregate's persistence plus every invariant all callers must obey,
  checked atomically (load, `rules::broken_rule`, write inside `db::immediate`, clock read
  inside). Rules stay here, not in services, because same-crate privacy can't stop callers
  bypassing a service.
- **Service**: only compositions and actor-dependent policy (`TaskService::create`,
  `finish`, `project_contexts`; `AgentService::find_or_register`). No pass-throughs.
- **Store**: the one entry point (`store.tasks()/projects()/agents()/task_service()`,
  `write`, `snapshot`). "One repo, one atomic op -> repository; anything composed -> service."

## Done

- Rule tables for update/delete/dependency; update judges before/after (closes milestone-flag
  sign-off bypasses, Done past unfinished prerequisites, reopen under in-progress work).
- Lease writes in one transaction via `LeaseState`; `now` read under the lock.
- Claims recover expired leases inline; recovery writes only when a lease expired.
- `claim_next` refuses a reused `lease_id` whose lease ended.
- `Store`; pass-throughs removed; `finish` checks the holder in-transaction (`Error::HeldBy`).
- `find_or_register` and lease replay in one transaction.
- `Error::ForeignKey` variant; `task delete` reports NotFound for a vanished row.
- Board loads in one snapshot; `Names::key` no longer panics.
- TUI reloads on a deadline; details cursor clamped on move.
- Schema version check removed (single developer; recreate the DB after schema changes).

## Decisions kept from existing tests

- `peg task status` lets a human move an agent's active task (ends the lease); only `done`
  requires the holder.
- Entering in_review or done keeps `claimed_by` as a record; ready/blocked/canceled unassign.

## Remaining

- Errors show task UUIDs instead of keys (structured error subject, render in CLI).
- N+1 queries in `task list`, `show`, and `project_contexts` (batch prerequisite query).
- CLI handler-per-command refactor; exit codes / JSON errors; `Prefix` newtype (case).
- `db::immediate` inside a caller's deferred `BEGIN`: no write lock up front, and a failed
  savepoint can't tell the caller SQLite already aborted the outer transaction.
- Schema CHECK constraints for lease/status invariants (now free to add).
- Separate `BoardStatus` enum; `claim_next` prefilter cost under the write lock.
- TUI: non-fatal reload errors, reanchor selection by task not index, label vs identity key,
  view-model module, unicode-width padding (coordinate with the task-list-panel session).
