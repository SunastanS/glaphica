# Coding rules

Human review is the main bottleneck. Keep changes short, direct, and easy to
catch up with. More comments, tests, assertions, or abstraction layers are
not inherently better.

## Comments and assertions

- Trivial comments are a burden. Do not narrate code or explain the obvious.
- Write minimal comments when there are several plausible approaches and
  the chosen approach is not the reader's first instinct. Explain the choice.
- Keep assertions selective and meaningful, not redundant.

## Tests

- Test design is independent work requiring deliberate thought. Tests
  written alongside an implementation often repeat its logic rather than
  challenge its assumptions; do not treat them as independent evidence.
- Do not add a permanent test suite as an incidental part of implementation.
  Retained tests need independent design: prefer fewer cases that establish
  stronger guarantees.
- Temporary tests are allowed while developing, but remove them when the
  work is done.
- A passing test count is not a useful summary on its own. Explain briefly
  what behavior was checked, what that establishes, and what remains unverified.

## Crates

- Do not create a new crate unless explicitly requested.

## Simplicity and abstractions

- Prefer simple, short code that a human can review directly.
- Avoid thin wrappers, packaging structs, and extra abstraction layers.
- A worthwhile wrapper or adapter must simplify its caller's work and needs
  deliberate, standalone design.
- If implementing a feature seems to require a new wrapper, stop and
  reconsider the design rather than introducing the abstraction incidentally.

## Component contracts and verification

- Check user input at its owning boundary. Internal callers pass resolved
  inputs and execution context; callees rely on those established invariants.
- Do not add recovery behavior for impossible internal states or repeat
  checks already guaranteed by construction or the caller.
- Derive expected behavior from the complete call chain before testing.
  When an end-to-end result matches that prediction, do not separately
  verify every intermediate step without a specific unresolved concern.

## Development dashboard

- Read `.dev-dashboard/dashboard.json` and its published snapshot when
  resuming work; retain the snapshot SHA before editing. The root agent is
  the single writer; other agents supply observations.
- Update meaningful progress, evidence, blockers and user decisions before
  handoff. Use `.dev-dashboard/build.py` with the original snapshot SHA.
- Keep the six agreed modules and acceptance identities stable. Scope or
  acceptance changes use an explicit baseline migration with the actual
  user authorization, as described in `.dev-dashboard/README.md`.
- Product acceptance scope is still a draft. Do not infer whole-product
  completion from the currently implemented engine or invent measurements.

## Design decisions

- Before designing or refactoring a component, read `docs/design-principles.md`
  and `docs/abstraction-layers.md`. They record user decisions and concept ownership.
- Keep confirmed decisions distinct from proposed API details; record subsequent
  user corrections in these documents.
