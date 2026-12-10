# Rust comments

Peg contributors use rustdoc for module and item documentation. Inline comments explain constraints that a reader cannot infer from the code.

## Module and item docs

Start a module with one to three `//!` sentences that name its responsibility and callers. Use `///` for types and methods. Name the type when describing its role. Describe a method's observable behavior in third-person active voice. Include units, failure conditions and side effects when they affect a caller.

Use backticks for identifiers. Link to Rust items with intra-doc links such as ``[`TaskRepository::claim_next`]`` when the item is in scope. Use plain text for general concepts.

## Inline comments

Explain why a decision matters. Name the exact constraint or component. Omit comments that repeat the statement below them.

A redundant comment repeats the query.

```rust
// Looks up the claim event.
```

An explanatory comment identifies the retry invariant.

```rust
// Recovery clears the lease from the task. The claim event still identifies a retry.
```

Update comments when the interface or invariant changes.
