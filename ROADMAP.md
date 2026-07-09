# soda roadmap

soda is agent-first version control for ordinary git repos. The next work is to polish the package experience and the day-to-day commands that sit on top of it.

## Near-term work

- Package behavior: refine `sd pack` / `sd apply` for portable `.dpk` packages, including manifest validation, replay safety, and clearer package errors.
- Command polish: tighten `sd status`, `sd diff`, and `sd submit` so package checkpoints and everyday edits feel like one smooth workflow.
- Recovery and replay: make it easier to create, inspect, and reapply a single change package without touching git history.

## Long-term work

- Make package checkpoints first-class in the agent workflow, with better defaults and fewer manual steps.
- Continue to improve the command surface so package behavior and regular editing feel consistent.
