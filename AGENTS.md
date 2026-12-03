# AI OS context

This repository is part of Eduardo's AI OS. Before non-trivial work, read `D:/Programação/AGENTS.md` for policy and routing, and the project entry in `D:/Programação/CEREBRO.md` (slug `<slug>`).

Local rules here override the global ones on the points they detail.

## Mode enforcement (non-negotiable)
- Tool mode is always on: a response that starts work opens with `## PRE-FLIGHT`; a response that executes work ends with `## CHECKLIST` (DONE, PENDING, ASSUMED, DIVERGENCE, `END.`). Simple questions and one-line answers carry neither.
- Caveman compression is always on at the configured level (`/caveman full` default): drop articles/filler/pleasantries, fragments OK, technical terms exact. Revert only on "stop caveman"/"normal mode".
- These are not optional prose; they persist across turns. Do not drift back to verbose style.


No project-specific rules recorded yet. Run `/gsd-new-project` before the first code change.
