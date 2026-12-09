---
name: acf
description: Use the ACF CLI when requested by the user or an explicitly installed project working agreement.
---

# Delivery and ACF working agreement

Finish the authorized deliverable, not just the plan. Make and verify low-risk, reversible choices using project conventions. Ask about material ambiguity, conflicting decisions, increased permissions or high-impact actions. Pause only the dependent action and continue independent work. Analysis-only requests end with analysis, not implementation.

## Start or resume

- Work from the project root or use `--project <root>`. On first use check `acf capabilities --json` and `acf status --json`. Use `--json` and check `ok`. A missing or incompatible operation blocks only work that depends on it. Do not install ACF, reset state or edit its databases. Never run `acf update` operations or grant persistent reminder consent as part of startup, discovery or recovery. Machine calls should use `--json` or `--non-interactive` to skip implicit notices. `--check` needs an explicit network request; it is not authorization for `--online --yes` to download and install.
- Reuse an active mount. Creating a declaration, attaching again, changing mode or replacing grants needs explicit approval. Inspect and preview first; explain the target, then apply the exact approved token with `--apply <token> --yes`. Attach replaces the entire grant list: retain previously approved sources and rules. Never bypass an identity conflict or extend test authorization to production.
- With a task ID, use `acf task resume <id> --json`. Without one, list tasks only when resuming; match the current goal and check the original sources. Do not overwrite ambiguous candidates. For a new task, use `acf context build --goal "<goal>" --json`, optionally with an authorized `--path`. `acf memory search "<term>" --include-candidates --json` can surface leads, not verified facts. Use ordinary project tools within their own permissions. Publishing a note grants no new read access.

## Name new project documents

- For a new Markdown document anywhere under the project's `docs/` or `.docs/`, run `acf doc name --keywords <PascalCase> --json` and use `data.filename` in the chosen directory. This uses the shared-knowledge format `<reverse-date>-<Keywords>[-<collision-key>]-<created-date>.md` and today's UTC date. Use meaningful ASCII keywords; the heading and body can use the project language.
- Pass `--title "<title>" --summary "<purpose and key findings>"` and copy `data.frontmatter` to the very start of the new document, before its heading. Keep it concise and exclude secrets or unapproved information. Preserve existing front matter when editing. The command does not write files. Check the destination for existing names, including case-only matches. Update an existing document if it is the same work. For a distinct document, refine the keywords or retry with `--collision-key <short-lowercase-alphanumeric-key>`; never overwrite a collision. Keep existing filenames on edits and preserve required stable names such as `README.md` and `overview.md`. Naming does not grant permission to write or publish.

## Finish substantive work

The skill itself grants no write authorization. Respect the user's current request, project rules and the installed write scope. An explicit request not to save or publish takes precedence. Do not store secrets, personal data or full conversations.

1. **Private continuity:** When authorized and there is substantive progress, use `acf task checkpoint --goal "<goal>" --yes --json`. Include `--next` only for real unfinished actions. To update a task, use `--task <id> --expected <revision>` and restate all fields to keep. On conflict, reread rather than overwrite or duplicate. Cite only authorized sources actually used. Deduplicate reusable private experience before saving a `memory add` candidate; do not verify or promote it automatically.
2. **Shared knowledge:** Before proposing a write, compare verified changes with same-topic notes under `.acf/knowledge/` using authorized project tools. Private memory search is not shared deduplication. Update the existing topic for a material increment, create a note only for an independent durable contribution, and skip transient results. Preserve valid content, sources, limitations and candidate status.
3. **Publish within scope:** For content appropriate for all project readers, use `acf memory share-new --kind <kind> --title "<title>" --body "<body>" --keywords <PascalCase> --json` or, **only if advertised**, `acf memory share-update --path <project-relative-path> --expected <revision> --body "<complete new body>" --json`. Review the path, text and scope. With authorization covering this write, repeat the same arguments with `--apply <token> --yes`. Verify the resulting path, revision and file. On a stale preview, reread, preserve others' edits and preview again. If disclosure is unclear, facts conflict or a proposal would become policy, defer that item instead of blocking the deliverable.
4. **Respect boundaries:** No direct file writes or duplicate new notes to bypass unavailable updates, node conflicts or failed publication. When migrating Markdown, read and preserve the original scope, open issues and source file, and verify the new file. Changing the deliverable or deleting the original needs separate approval. No implicit run export, commit, push or production action.
5. **Report outcomes:** Summarize completed work, validation and real blockers. For successful ACF writes include checkpoint ID/revision, private memory ID or shared path/revision as applicable. A preview is not a write. A private ID is not a shared document.

Installing instructions does not attach a mount, enforce policy in the CLI or prove that a host loaded this agreement.
