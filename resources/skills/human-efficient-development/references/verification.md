# Machine verification and evidence

Use when tests are absent, a claim crosses a simulated boundary, or a result may no longer apply. Prefer a check that can disprove the claim over a broad but unrelated suite. Keep all required repository checks.

## Design a check before expanding the implementation

1. State the acceptance criterion in observable terms. Derive the expected result from a requirement, established contract, trusted example, or known-good baseline, not just the new code.
2. Inspect the repository's documented commands and existing fixtures. Use isolated data and an authorized environment. Identify side effects before running migrations, writes, or integration tests. Never use live charges or production changes as test shortcuts.
3. Choose the smallest check that crosses the relevant boundary. For a bug, reproduce before fixing when feasible. For a refactor, capture behavior before and compare after. For new behavior, include a representative failure case where risk warrants it.
4. Run it and inspect the assertions, selected cases, logs, and skipped checks. Confirm that the test actually exercised the behavior. An empty selection, a successful build, or an unrelated green suite is insufficient.
5. Run impacted regression checks and mandatory gates on the delivery candidate. If access or tooling is missing, document the limitation and try safe alternatives rather than immediately delegating testing to the user.

| Claim | Useful check | What it cannot establish alone |
|---|---|---|
| A calculation obeys a business rule | Boundary examples or property tests against the rule | Persistence or UI rendering |
| An order survives restart | Write, restart the isolated service, and read via its public API | External payment behavior |
| A callback updates state only once | Send a duplicate fixture and assert the stored state and effects | Provider delivery or live configuration |
| A browser workflow works | Drive the journey, assert visible state and persisted effects, inspect relevant errors | Whether the wording feels natural to the intended user |
| A change meets a performance target | Repeat a representative workload under comparable conditions | Production behavior outside that workload |

When no suitable test exists, use a reproducible probe. Add a maintained test when it protects a recurring behavior or meaningful risk. Do not build a general test framework for one low-cost assertion.

## Keep claims bounded

Record one compact entry per meaningful criterion, or link to existing CI evidence. Include revision plus relevant uncommitted changes, environment, substitutes, command or steps, expected and observed outcomes, and a status. Redact sensitive data.

| Status | Meaning |
|---|---|
| `pass` | The assertion ran and held in the stated scope. |
| `fail` | The assertion ran and did not hold. |
| `blocked` | A named prerequisite prevents execution; give the restore condition. |
| `not-run` | No run yet; give the reason and next action. |
| `stale` | Prior evidence no longer supports the current claim. |

Example, not an actual run:

```text
E13 | candidate C4 | isolated DB + simulated callback | send event twice
Expected: one paid transition. Observed: one transition. pass (simulation only).
E14 | candidate C4 | provider sandbox | blocked: test account not enabled.
Resume: verify access and run a provider-originated event before claiming integration.
```

## Interpret failures and changes

Separate baseline failures from regressions. If the cause or impact is uncertain, report uncertainty. An intermittent failure remains unresolved until explained; do not rerun until green, remove assertions, or silently skip required checks.

When an input, contract, implementation, dependency, fixture, or environment changes, trace downstream assertions and human judgments. Mark invalid evidence stale and reopen affected checks. Keep unaffected evidence if its applicability is clear. For example, changing currency units affects comparison, display, and relevant human approval, but not an independent login check. Verify affected behavior before asking for renewed acceptance.
