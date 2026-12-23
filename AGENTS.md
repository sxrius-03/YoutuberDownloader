<!-- ai-os:start -->
## AI OS context

This repository is part of Eduardo's AI OS. Before any work, read `D:/Programação/AGENTS.md` for policy and routing, and the project entry in `D:/Programação/CEREBRO.md`.

Local rules in this file override the brain rules on the points they detail.

## Mode enforcement (non-negotiable)
- Tool mode is always on: a response that starts work opens with `## PRE-FLIGHT`; a response that executes work ends with `## CHECKLIST` (DONE, PENDING, ASSUMED, DIVERGENCE, `END.`). Simple questions and one-line answers carry neither.
- Caveman/ponytail compression stays at the level active in the session (record it in PRE-FLIGHT); revert only on "stop caveman"/"stop ponytail"/"normal mode".

## Session start (orient)
- `git status` + current branch. On `main`/`master`, create `work/<yyyy-mm-dd>` before the first edit; on a feature branch, stay on it. Never work on `main` in a project repo.
- Read `.planning/STATE.md` and the first 40 lines of `.planning/ROADMAP.md` (or root `ROADMAP.md`/`TODO.md`) when present.
- Confirm `graphify-out/graph.json` exists and is fresh; run `graphify update <path>` when absent or stale, before the first graph-dependent question. Report counts from tool output.

## Graphify first (search route)
- Query the graph first (`graphify query`) for codebase, architecture, file-relationship, documentation and decision questions, symbols included.
- Text search (grep) is fallback only when no graph exists, the node/term is absent from the graph, or the target is outside graph coverage. State the fallback reason.
<!-- ai-os:end -->

Local rules: read `CLAUDE.md` in this repo for project commands and architecture; it overrides the brain rules on the points it details.
