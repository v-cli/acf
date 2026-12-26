# Choosing the next increment

Use when several tasks look urgent, an external dependency is missing, or an existing plan no longer fits. Return a next action and its stopping condition, not a new backlog by default.

## Filter before ranking

1. Reconcile the latest scope and evidence. Reopen affected results, inspect blockers whose prerequisites changed, and revisit deferred work at its trigger. Recheck all prerequisites before marking an item ready.
2. For each proposed task, name the required outcome it serves. Drop unrelated improvements from the active queue. A suggested improvement is not a commitment.
3. Separate executable preparation, simulated checks, and authorized real operations. A task is eligible only if its hard dependencies, permissions, environment, and write ownership are satisfied. Do not let urgency override eligibility.
4. When dependencies form a cycle, identify the specific assertion that each edge needs. Split contract definition, implementation, and integration checks. A fixture can unblock contract work but cannot prove real integration. If the cycle requires an external decision, isolate it and continue elsewhere.

## Rank eligible work

Apply the first matching priority. Justify exceptional priority with an observable risk or blocked criterion, not words such as "foundational" or "future-proof".

| Priority | Admission test | Stop as soon as |
|---|---|---|
| P0 | A concrete safety, data, regression, or feasibility risk could invalidate this delivery. | A safe baseline is restored or a decisive experiment selects a viable route. |
| P1 | An immediate prerequisite blocks a required check for the current minimum outcome. | The dependent check can run. |
| P2 | No real thin path exists yet for this delivery. | One repeatable input reaches real implementation and produces observable output. |
| P3 | A required main scenario is still unusable. | That path meets its agreed minimum. |
| P4 | An agreed branch, error case, boundary, or recovery behavior is missing. | The relevant acceptance check passes. |
| P5 | Explicit refinement or candidate regression remains. | The stated target is met. |

Validation belongs to every increment. Do not delay it to P5. A helper for a later refinement inherits that refinement's priority. Do not restart P2 for every module or promote every speculative risk to P0.

Within one priority, compare in order: more distinct required paths unblocked, longer remaining hard-dependency chain, lower confirmed maturity, faster useful evidence, then stable task ID. Use dependency depth rather than invented time estimates. For a small queue, compare directly; no scoring system is needed.

## Worked choice

Assume order creation already works, lookup is incomplete, and payment needs a sandbox.

| Candidate | Disposition |
|---|---|
| Run a live sandbox check without access | Blocked; record the access condition. |
| Seed one isolated order needed by the lookup check | P1; stop after the fixture can be read. |
| Fetch an order by ID and assert amount and state | P3 once the fixture exists. |
| Build a reusable generator for every future test | Exclude; not needed to check this outcome. |
| Tune animation with no acceptance target | Exclude; do not fill waiting time with polish. |

Select the fixture, then re-rank. If access returns during lookup verification, finish the safe check and re-rank rather than preempting it. Suspend immediately for an actual safety issue.

## Reconcile an empty queue

Compare the original required outcomes with current evidence. Restore missed tasks, including overdue essentials, before treating the queue as empty. If only external blockers remain, name the smallest action that removes each blocker, preserve the resume point, and stop. If only ready human judgments remain, batch them. Never infer completion from queue length.
