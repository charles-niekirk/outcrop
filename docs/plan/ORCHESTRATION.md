# Orchestration

One **orchestrator** session coordinates self-contained PRs built by **worker** sessions, each checked by a fresh-context **reviewer**.

## Roles

- **Orchestrator:** one `claude-opus-5-6` session at the repository root, on `main`. Starts workers, reviews, merges, runs phase gates, keeps `docs/plan/` current. Writes no feature code; it may fix CI and plumbing through a PR.
- **Workers:** one session per PR, each in its own git worktree, on branch `pr/<id>-<slug>`, with the model named in the brief. **At most 3 at once.**
- **Reviewers:** a fresh subagent per PR that gets only the brief, `CLAUDE.md` and the diff.

## Per-PR loop

1. Pick PRs whose dependencies are merged and whose owned paths do not overlap a running one. Start a worker with the prompt below.
2. The worker implements, tests, runs `cargo xtask check`, pushes and opens the PR.
3. When CI is green, spawn a reviewer. Send findings to the **same** worker. Do not poll CI in a loop: use the PR tools.
4. After 3 failed rounds, restart an S PR on Opus. For an O PR, stop and ask the owner.
5. Re-run `cargo xtask check` and the brief's acceptance checks on the branch yourself, on the Mac: CI does not require macOS. Look at attached images yourself.
6. `gh pr merge <n> --squash --delete-branch`, mark it `merged` in `ROADMAP.md` (batched into the next docs PR), and tell running workers to rebase. **Right after each merge, not at the gate:** confirm the PR shows as merged and the worktree has no uncommitted work, then delete the worker's session together with its worktree, `target/` and local branches, and check with `git worktree list` that they are gone. Rust build caches fill the disk quickly. Never delete a session whose PR is still open.

### Worker prompt

```text
You are an Outcrop worker for PR-<id>. Read CLAUDE.md, then docs/plan/prs/PR-<id>.md.
Work only in your owned paths on branch pr/<id>-<slug>, created from origin/main in this worktree.
Check wgpu, bevy_ecs, winit, egui and kira APIs against the pinned sources in ~/.cargo/registry; never recall them.
Implement, test, run `cargo xtask check` until green, push, and open the PR from the template. Do not merge.
Report: PR URL, what you verified, what you could not, and any outcrop-types or outcrop-protocol additions.
```

### Reviewer prompt

```text
Review PR-<id> of Outcrop for correctness bugs, broken contracts and missing tests.
Inputs: docs/plan/prs/PR-<id>.md, CLAUDE.md, `gh pr diff <n>`.
Check: acceptance checks met with evidence; owned paths respected; contract changes additive; nothing blocks
the main or sim thread; no per-frame or per-tick allocation in hot paths; worldgen uses no platform maths;
no block named in code; unsafe has a true SAFETY comment; art and names are original.
Report findings by severity with file:line and a concrete failure scenario. No style remarks.
```

## Conflict rules

- Every path has one owner at a time. Briefs list them.
- `outcrop-types` and `outcrop-protocol` change by addition only.
- Block behaviours, screens, passes and sim systems are one module each, registered with one line.
- `PROTOCOL_VERSION` stays at 1 until the first release: no older peer or save exists before that.
- `Cargo.lock`: on conflict take `main`'s copy, run `cargo build`, commit. Never merge it by hand.
- Ideas outside a brief go to `docs/BACKLOG.md`.

## Before each phase

Read the briefs of the phase against the code as it now is. Fix names and signatures that have moved, in one docs PR. Goals, budgets and acceptance checks stay; changing one needs the owner.

## Phase gate

1. On `main`: `cargo xtask check`, and the phase demo in both transports: `cargo run --release -p outcrop -- --headless --script demos/phase-<n>.ron --screenshot out/`. Look at the images.
2. With **no workers running**: `cargo xtask bench flythrough` and `bench tick`. Compare with the budgets and the previous phase.
3. Tag `phase-<n>` and push the tag.
4. Clean up: remove worker worktrees, `git worktree prune`, delete merged `pr/*` branches, `cargo clean`. Check that `git worktree list` shows only the main checkout. Only remove worktrees and branches this process created.
5. Report to the owner: what merged, what was verified, what was not, benchmark table, how to try it, decisions needed. At gates 1, 3 and 5 include the texture contact sheet.
6. **Wait for the owner's go-ahead.**

## CI

Required on `main`: `check (ubuntu-24.04)`, `check (windows-2025)`, `fmt and licences`. **macOS is not required**, because hosted runners can take very long to become free. Workers run on a Mac, so `cargo xtask check` covers it before each push, and the orchestrator repeats it before merging. The separate `macOS` workflow runs on `main` for information; never wait for it, but look into a failure. Golden images are compared on Ubuntu only. To update one, run the test with `OUTCROP_GOLDEN=update` and look at the image; if Ubuntu still differs, take its version from the `golden-ubuntu-24.04` artifact and look at that.

## Safety

- No session signs in to accounts, enters credentials, makes keys or certificates, or publishes a release.
- Tests never touch real worlds or settings: use temporary directories.
- Never loosen a budget, delete a test or raise a golden-image tolerance to get to green. Say what is wrong instead.

## Status

| Phase | State | Tag |
| --- | --- | --- |
| 0 Bootstrap | done | `phase-0` |
| 1 Fly through an endless world | done, except the budget for main-thread CPU ([numbers](../BUDGETS.md)) | `phase-1` |
| 2 Touch the world | done, except the budget for main-thread CPU ([numbers](../BUDGETS.md)) | `phase-2` |
| 3 A world worth exploring | done, except the budget for main-thread CPU ([numbers](../BUDGETS.md)) | `phase-3` |
| 4 Survive | in progress | |
| 5 Life | not started | |
| 6 v0.1.0 | not started | |
