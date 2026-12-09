# Architecture review (2026-12-09)

Combined findings from /code-review plus five area reviews (db, task, service, cli, tui).
Fixed on this branch: TaskService reused in CLI helpers, redundant status query on create,
`write_or_replay` and `AgentService::find_or_register` now run in one write transaction.

## Target architecture (agreed)

- **Domain** (`task/model.rs`, `task/rules.rs`): pure; declarative rule tables.
- **Repository**: one aggregate's persistence plus every invariant all callers must obey,
  checked atomically (load, `rules::*`, write inside `db::immediate`). Rules stay here, not in
  services, because same-crate privacy can't stop callers bypassing a service.
- **Service**: only compositions (several writes/repos) and actor-dependent policy. No pass-throughs.
- **Callers**: one `Store { conn, clock }` handing out `tasks()/projects()/agents()`;
  "one repo, one atomic op -> repository; anything composed -> service".

## Phase A: task rules (highest value)

1. Generic `Rule<C>` + `broken_rule(rules, &c)`.
2. `UPDATE_RULES` over `Transition { before, after, prerequisites, dependents }`. Build `after`
   in Rust (`apply`), check, write full row; drop IIF/CASE + `patch`. Fixes:
   - unflag milestone + Done skips sign-off; unflag canceled milestone unblocks dependents;
     unflag then delete dodges guard (judge on before/after, freeze flag when active/closed).
   - plain task Ready->Done with unfinished prerequisites; reopen while dependents underway;
     Active->Blocked/InReview/Canceled leaves `claimed_by` with no lease.
3. `DELETE_RULES` over `{ task, dependents, subtask_count }`; generalize to "unfinished with
   dependents" (deleting any unfinished prerequisite silently unblocks dependents).
4. Lease ops: `LeaseState { Live, Expired, CompletedByThis, Ended, HeldByOther }` classified
   inside the transaction; read `now` inside the closure (today a `complete` can pass up to
   busy_timeout after expiry). Replace `write_or_replay`.
5. `Candidate.now`; "already claimed" = live lease; claim recovers an expired lease inline.
6. `claim_next` idempotency: look up `(claimed_by, lease_id)` with no status filter; ended -> Conflict.
7. `DEPENDENCY_RULES`: no unfinished prerequisite on a started task; no canceled-milestone prerequisite.

## Phase B: layers

- `Store`; delete 10 `TaskService` pass-throughs; `TaskService::finish(task, actor)` in one
  transaction (CLI `finish` races, and `task status X done` bypasses the holder check).
- `recover_expired_leases`: SELECT EXISTS first so read commands/board ticks don't take the write lock.
- `Error::ForeignKey` variant so `explain_foreign_key` can't rewrite real `InvalidInput`.
- `db::immediate` savepoint path: detect aborted outer txn (`is_autocommit` after failure),
  drop guard for panics, refuse/flag nesting in a deferred read txn.
- Board: load names + contexts in one read snapshot with batched queries (N+1, and
  `Names::key` can panic on a project created between the two reads). Make `Names::key` non-panicking.
- `Session::agent()` should not silently register typos.

## Phase C: TUI bugs (coordinate with the task-list-panel session)

- Reload uses a deadline, not `poll` timeout (input starves refresh).
- Reload failure non-fatal; show error line.
- Clamp details cursor in model (`show`), not `render` (panic path).
- Reanchor selection by task/section, not index; separate display label from identity key.

## Deferred / needs decision

- Schema migrations (`MIGRATIONS` table) and CHECK constraints for lease/status invariants;
  any schema change needs a version bump and existing DBs have no upgrade path.
- Errors show task UUIDs instead of keys (structured error subject, render in CLI).
- CLI handler-per-command refactor; exit codes / JSON errors; `Prefix` newtype (case).
- Separate `BoardStatus` enum; events ordering by `id`; project delete vs events policy.
