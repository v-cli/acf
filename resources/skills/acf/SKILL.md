---
name: acf
description: Use ACF to recall project context, resume tasks, or save useful memory when the user explicitly invokes ACF or requests ACF-managed memory.
---

# ACF

Use the ACF CLI; do not edit its databases or state files directly.

1. Check `acf capabilities --json` for a compatible runtime and supported operations. If unavailable or incompatible, explain the limitation and stop; do not install or emulate it automatically.
2. Resolve the current project, node, and task through supported CLI operations. Ask if the target is ambiguous. Retrieve only relevant, authorized context before acting.
3. Classify new information: task progress, hypothesis, verified fact, decision, or reusable procedure. Skip repetition, casual chat, and secrets. Model claims are not verified evidence.
4. Persist only within explicit or previously granted authorization. Keep checkpoints and private candidates in local user storage. Shared project knowledge requires approval covering that write. Preserve sources, scope, and uncertainty; do not promote candidates automatically.
5. Use supported CLI operations and required previews/confirmations. Let ACF resolve storage paths. Report what actually succeeded, its scope, and anything still pending.

Do not archive full conversations, share across projects, or send content to external services without separate authorization. This skill is an on-demand entry point, not a background listener or guaranteed per-message memory hook.
