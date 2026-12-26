# Progress review and course correction

Use during a long increment, a stall, a proposed interruption, or a requested progress audit. Review at meaningful events; do not claim background monitoring. For an audit-only request, recommend changes without implementing them.

## Compare the current gap with the last checkpoint

1. Restate the minimum delivery outcome, the unresolved criterion, the next assertion, and where this increment must stop. If any are missing, recover them from the request and current workspace before adding tasks.
2. Identify what changed: a required assertion now holds, a dependency became usable, or an experiment excluded a concrete cause. A failed experiment can inform the next action without satisfying an acceptance criterion.
3. Compare required paths with similar targets. Consider only work that can proceed now. Existing mature modules and externally blocked paths are not themselves evidence of drift.
4. Apply the smallest correction below. Recheck its effect at the next increment or sooner if risk changes. Keep routine checks internal.

## Signals and actions

| Signal | Trigger | Correction |
|---|---|---|
| Excess depth | An eligible main path is unusable while another gets cosmetic work, or comparable paths differ by at least two maturity levels. | Check for a real dependency or risk exception. Otherwise pause polish and advance the weaker path. |
| Expanding scope | A new subtask cannot name the evidence it supplies or the check it unblocks. | Stop adding it. Keep optional suggestions outside the active scope. |
| Infrastructure detour | A fixture or tool already supports the next check but generalization continues. | Run that check now. Require a concrete blocked criterion before expanding tooling. |
| Stalled delivery | Two successive increments add no useful evidence, unlock no dependency, and eliminate no risk. | Reduce to one observable experiment; if infeasible, name the missing prerequisite. |
| Repeated failure | Two attempts on the same gap yield no new information. | Stop repeating the method. Test a different hypothesis or isolate the blocker. |
| Verification debt | A completed item lacks applicable evidence or relies on a simulated boundary for a real claim. | Reopen the criterion and separate simulated from real checks. |
| Unnecessary interruption | A machine can run the proposed user check, or a current answer already exists. | Run the check or reuse the answer. Preserve mandatory human reviews. |
| Local blocker spreading | One dependency is missing but independent authorized work is ready. | Freeze only the dependent actions and choose another outcome. |
| Direction or authority conflict | A correction changes scope, business semantics, cost, or authorization. | Pause affected actions and propose a decision or request permission. |

Counters follow the same unresolved gap across renamed tasks and handoffs. Do not count generated files, repeated test runs, or additional subtasks as progress. Use the thresholds as prompts for review, not a reason to override evidence or safety rules.

## Report the change, not every check

For reversible, authorized reordering, act and summarize at the next milestone. For a material deviation, explain the impact and recommended correction promptly. If a user decision is needed, give the alternative and what can proceed in parallel. Avoid fabricated completion percentages or estimates.

Example update:

> Order creation and lookup now pass against isolated storage. Payment is verified only with simulated callbacks. I deferred table styling and moved duplicate-event handling ahead of it because it affects stored state. Sandbox access was already requested; no new action is needed from you.

For an audit, distinguish confirmed findings from unknowns and finish with an ordered next action, its expected evidence, and the point at which to stop or ask again.
