# Planning by user outcome

Use this guide when several paths compete for attention, the repository is unfamiliar, or the next milestone is unclear. For a planning-only request, stop after returning the plan. Do not start implementation or write project records unless requested.

## Map only what the goal touches

1. Identify the actor, triggering input, expected observable result, and explicit exclusions. Preserve any user-defined delivery order or review gates.
2. Trace one representative input through the actual entry point, business rules, storage or external boundary, and output. Locate existing tests and the smallest safe environment. Mark unknowns as unknown, not missing.
3. List required user journeys and the smallest demonstration of each. Distinguish a hard dependency (the result cannot be checked without it) from a preference (it would be convenient).
4. Identify assumptions that could force a redesign. For each, specify an experiment, what would change the plan, and when to stop investigating. Isolate unavailable dependencies instead of assuming they work.
5. Choose one end-to-end increment. Include a check in that increment and detail later work only enough to expose dependencies, risks, and human decisions.

For a refactor, the first outcome can be an unchanged observable contract captured by a characterization test. For a defect, start with a failing example. For a library or CLI, a public call or command and its output can be the entire path. Do not add a UI or service solely to demonstrate breadth.

## Keep two views separate

**Path maturity** describes one outcome. Use the highest level supported by current evidence. Note unverified implementation separately. Do not average levels or convert them to percentages.

| Level | Evidence for this path |
|---|---|
| L0 Understood | Entry point, gap, and acceptance condition identified. |
| L1 Runnable | A repeatable input exercises real implementation and yields observable output; substitutes are named. |
| L2 Usable | The main success case works through its required real boundaries. |
| L3 Complete | Agreed business branches work. |
| L4 Robust | Required failure, permission, compatibility, and recovery checks pass. |
| L5 Candidate | Relevant quality targets and candidate checks pass. |
| L6 Accepted | Required human judgments are valid or unnecessary, and delivery conditions hold. |

**Project stage** describes the first applicable unmet milestone for this delivery. Start where current evidence puts the project. Continue independent work even when one milestone is blocked. Do not lower a mandatory quality bar to advance a stage.

| Stage | Exit condition |
|---|---|
| S0 Understand | Scope, current behavior, test entry points, and unknowns are clear. |
| S1 Plan | Required paths, risks, dependencies, and first assertion are identified; critical unknowns are tested or isolated. |
| S2 Run | One thin path reaches L1 under a repeatable check. |
| S3 Close the loop | The first required scenario reaches L2, including necessary integration evidence. |
| S4 Cover | Each required path meets its agreed minimum usable outcome. |
| S5 Complete | Required branches and risk-specific negative checks pass. |
| S6 Refine | Explicit usability and performance targets hold; skip if none apply. |
| S7 Prepare | Candidate identified, required machine checks passed, deferred essentials reconciled, and any acceptance setup ready. |
| S8 Accept | Every required human judgment is accepted for the relevant version; skip if none apply. |
| S9 Deliver | Required defects closed, affected checks rerun, approvals still valid, and delivery summary ready. |

Skip only inapplicable stages. If evidence changes, return to the earliest affected condition without resetting unrelated work. Security, data integrity, and authorization apply throughout.

## Example: concise kickoff

> Goal: create and track an order; no production release. The API and storage exist. Lookup has no end-to-end check, and payment is simulated only. First, write an order in an isolated database and fetch it by ID through the API. Stop when amount and state match. Meanwhile, determine whether sandbox access is available. No decision needed now.

For a larger plan, add one row per required journey with its current evidence, remaining gap, dependency, and next check. Do not ask the user to approve the plan unless a real decision or review gate requires it.
