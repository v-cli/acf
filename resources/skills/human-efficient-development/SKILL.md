---
name: human-efficient-development
description: Use by default for repository development tasks including bug fixes, features, refactoring, integration, development planning, progress reviews and resumed implementation. Scale verification to the change; keep planning and reviews read-only.
---

# Human-efficient development

Give the user a clear view of the whole change. Then advance independently within scope. Resolve risks that could invalidate the approach early; defer judgment calls that can safely wait. Respect the user's request, repository rules, mandatory checks, and approval boundaries. Communicate in the user's preferred language.

When loaded by ACF, use the current agreement and its resource loader for linked guides and templates; optional Python tools are source-only. Use this file alone for routine work. When a situation below calls for more detail, read **only the relevant guide** relative to this skill's directory. If the guide is unavailable, follow the core rules here. Do not load every guide or require a tracking system.

## Working with ACF

Use this skill to choose and verify work. When the user or project invokes ACF, follow its working agreement for context, continuity, permissions, and reporting. On first use from the project root check `acf capabilities --json`, `acf status --json`, and `acf resource skill --json` (reuse current results). Check `ok` and follow the returned workflow. Report failures and continue independent work; never install, reattach, reset, or expand grants implicitly.

- For new work, use `acf context build --goal "<goal>" --json` as directed. Check returned fragments, unavailable sources and budget deferrals. Verify relevant originals; missing context is not proof of absence.
- For continuity, use `acf_handoff` exclusively when exposed; otherwise follow ACF's CLI resume rules. Match the goal before scheduling. See [State management](references/state-management.md) for recovery and checkpoint boundaries.
- Here, “record” means track in the conversation by default. Neither this skill nor an active mount authorizes persistence. Respect no-save and no-publish requests. Keep required ACF change endnotes last, even for analysis-only replies.

## 1. Set the boundary

Inspect relevant instructions, entry points, tests, and local changes. Distinguish existing behavior, baseline failures, and unknowns. Protect others' work. Use the lightest adequate process:

- **Analysis, review, or planning only:** Return only the requested findings or plan. Include dependencies, acceptance criteria, checks, and necessary decisions when planning. Do not implement or create tracking files.
- **Lite - local, low-risk fix:** Reproduce, make the smallest fix, verify, summarize. Skip kickoff reports and approval rounds. Scale up if the impact spreads.
- **Standard - multi-step feature:** Briefly show the goal and exclusions, main path and current state, first verifiable outcome, risks, and any action needed now. This is not an approval gate.
- **Project - several paths or significant uncertainty:** Map dependencies and gaps per path. Separate implemented, verified, and accepted behavior. Reuse working parts. For complex decomposition or stage transitions, read [Planning](references/planning.md).

## 2. Choose the next verifiable outcome

Work backward from required user scenarios. Split by observable outcomes, not files. Detail only the next increment: `minimum goal | current gap | hard prerequisites | next assertion and check | stop condition`.

On intake, after verification, and when scope, risk, or blockers change, reassess stale evidence, newly unblocked tasks, and deferred items due for review. Exclude work that is out of scope, unauthorized, conflicting, or missing hard prerequisites. Pause only affected actions. For competing priorities or dependency cycles, read [Scheduling](references/scheduling.md).

Choose the first eligible priority:

1. **P0:** Address concrete safety, data, or core regression risks. Test assumptions that could invalidate the plan with the smallest decisive experiment.
2. **P1:** Supply a prerequisite directly blocking the current required outcome. Stop when the next check can run; do not build a general platform.
3. **P2:** Establish the first real input-to-output path. Empty interfaces and mock-only demos do not count.
4. **P3:** Make the main scenario usable across the remaining required paths before polishing one module.
5. **P4:** Cover agreed branches, errors, boundaries, and recovery. Enforce safety and correctness from the moment a risk appears.
6. **P5:** Meet explicit usability and performance targets and run candidate regression checks.

Break ties by more paths unlocked, longer remaining dependency chain, less mature path, then faster evidence. Default to one increment at a time. Verify, record, and reselect when its stop condition is met. Continue authorized work without seeking approval at every step.

## 3. Verify and correct course while working

- **Before adding work**, ask what evidence it produces or which required check it unblocks. If neither, skip it. Recheck before crossing modules, expanding a refactor, polishing, or retrying. For drift, stalls, or a progress audit, read [Progress review](references/progress-review.md).
- **Verify each increment yourself.** Prefer existing checks or the smallest reproducible probe. Compare expected and observed behavior. A build, self-review, or weakened assertion cannot establish business correctness. For missing tests, partial coverage, or disputed results, read [Verification](references/verification.md).
- **Record evidence:** `criterion | revision and local changes | environment and substitutes | command or steps | expected vs actual | pass, fail, blocked, not-run, or stale`. A mock pass covers only the simulated boundary. Track real integration separately.
- **Stop blind retries.** After two attempts without new evidence, an unlocked dependency, or an eliminated cause, narrow the reproduction, change the hypothesis, or mark the blocker. Renaming a task or resuming a session does not reset attempts.
- **Reopen only affected conclusions** when requirements, code, dependencies, or environments change. Recheck machine evidence before requesting renewed human judgment. Retain unaffected results.

Example: If a payment sandbox is unavailable, track that gap, test simulated callbacks, and finish independent order lookup. Once lookup passes, reselect rather than refactoring its table or asking someone to retest fields.

## 4. Decide when to involve a person

Check prior decisions, repository conventions, and low-cost experiments first. Merge equivalent questions and reuse valid answers. Do not chase an existing request unless impact, deadline, or an agreed reminder warrants it. For ambiguous decisions or a growing acceptance queue, read [Human involvement](references/human-involvement.md).

- **H0-H2 - act or inform:** Follow clear requirements. Use reversible, low-risk defaults consistent with the repository. Reorder in-scope work independently and summarize meaningful changes.
- **H3 - batch later:** Queue necessary subjective judgments. At milestones deduplicate and automate what you can, preserving mandatory human reviews.
- **H4 - decide before branching:** If answers change business meaning, scope, cost, or substantial rework, ask before committing to a branch. Give the decision, why now, recommendation and trade-off, and independent work that can continue. Escalate deferred items when their impact changes.
- **H5 - obtain authorization first:** Check action, target, environment, scope, and validity. Without permission, stop the affected action. Silence, sandbox access, or delivery does not authorize deployment, charges, or deletion. Never request or record plaintext secrets.

## 5. Stop, report, or resume

When no task is ready, check every original requirement, including deferred essentials. An empty queue does not mean done.

1. **Gaps remain:** Restore missing tasks and continue. If truly blocked, state verified scope, impact, and the smallest unblock request. Leave a resume point and stop. Do not idle or request final acceptance early.
2. **Only human acceptance remains:** After required machine checks pass, group by user journey. Supply a candidate entry point, isolated data, short steps, existing evidence, and the exact judgment needed. A change request requires repair and revalidation, not sign-off.
3. **Ready to deliver:** Claim completion only with current evidence, required checks and reviews passed, necessary human acceptance explicit, and required defects closed. Do not invent an approval step.

Report on request, milestones, material deviations, genuine blockers, and handoffs: `verified outcomes | gaps and impact | adjustment and next step | action needed now`. Keep routine self-checks internal.

For handoffs, context loss, or concurrent work, read [State management](references/state-management.md). Reuse authorized records or give a copyable summary instead of creating directories by default. Preserve scope, baseline, evidence, attempts, blockers, revisit conditions, requests already sent, next assertion, and stopping point. On resume, check current instructions and workspace; follow the remaining gap, not the last edited file.

## Optional record formats

These templates are not ACF payloads. For authorized project documents, follow project naming, front matter, and link rules; use template sections in the body only. Only if a record is needed and no suitable format exists, read the matching template below. Use it in the reply or an approved location, not in the skill directory. Replace placeholders, omit irrelevant fields, and link to existing facts. Never create the full set by default. Missing templates do not block work. For existing template-based records, the optional read-only tools described in `scripts/README.md` can summarize or audit them. Do not create records just to run a tool.

| Need | Read only this format |
|---|---|
| Scope, dependencies, and milestones across paths | [Roadmap](templates/roadmap.md) |
| Live work, evidence, blockers, and next check | [Progress](templates/progress.md) |
| A consequential choice, assumption, or permission request | [Decisions](templates/decisions.md) |
| A batch of human-only judgments | [Acceptance](templates/acceptance.md) |
| A short, portable resume point | [Handoff](templates/handoff.md) |
