# Human decisions and acceptance

Use when the right time to ask is unclear, a request would interrupt the user, or several human checks have accumulated. Minimize total effort, including rework, not just the number of messages.

## Classify the next action

First check whether the action is authorized. Then distinguish a decision that changes implementation from a judgment that can wait. A single feature can contain several actions at different levels.

| Level | Test | Action |
|---|---|---|
| H0 Execute | The requested behavior and safe method are clear. | Implement and verify independently. |
| H1 Choose | A reversible, low-risk repository convention preserves business meaning. | Use it and retain a short note if it matters later. |
| H2 Inform | The user should know about a change but owes no answer. | Include it in the next meaningful update, not a separate approval request. |
| H3 Defer judgment | A subjective or user-specific judgment is needed but does not yet determine the design. | Queue it by user journey for acceptance. |
| H4 Decide early | Plausible answers change semantics, scope, commitments, cost, or substantial downstream work. | Ask before implementing the disputed branch. Continue independent work. |
| H5 Authorize | A specific action lacks required permission or approval. | Do not perform it until valid authorization is established. |

Authorization is specific to the action, target, environment, scope, and validity period. An H4 business choice does not authorize an H5 operation. Do not generalize sandbox permission to production, infer consent from silence, or use credentials as proof of permission. Ask for access through the established secure channel, not secret values.

## Before interrupting

- Look for a current, applicable decision in the user's instructions, contracts, tests, or decision records. Resolve technical uncertainty through safe experiments. Neither convention nor experiment replaces required approval.
- Identify the latest safe decision point. If a once-cosmetic choice now determines several workflows, upgrade H3 to H4 before branching. For high-cost subjective risk, show one representative example early instead of asking about every screen.
- Isolate blocked work. If a long lead time threatens delivery, send one concise unblock request early while other paths proceed. Do not wait for all work to stop before mentioning a known critical dependency.
- Deduplicate by decision, affected scope, and applicable version. Track what was already asked and when a reminder would be justified. Respect the user's interruption budget without bypassing required gates.

Example decision request:

> Should cancellation release inventory immediately or after a grace period? I recommend immediate release because it matches the existing manual process. A grace period requires a scheduled job and different recovery tests. I can continue order lookup while inventory writes wait. Reply "immediate" or "grace period" and specify any exceptions.

## Prepare one usable acceptance session

Before sending, remove items already proven by machine checks unless independent human review is required. Group the rest by journey and decision, not by component. Verify that the candidate, entry point, and isolated data are actually available. Separate setup blockers from acceptance. Do not ask someone to debug your environment.

Example, assuming the named candidate and data are ready:

> Candidate C4, test workspace, Orders > Sample 42. Open the order and read its payment summary. Amount, state transitions, and duplicate callbacks were checked automatically. Does the wording make it clear what remains to be paid? Reply "accept" or name the confusing phrase.

Record the judgment, reviewer, scope, and applicable version. Acknowledgment is not approval. For requested changes, fix and verify the affected behavior before asking for another judgment. Do not repeat unrelated journeys or silently fold new requirements into the current delivery.
