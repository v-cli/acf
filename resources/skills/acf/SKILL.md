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

- Follow the installed project's naming instructions. The current default for new ordinary task documentation under `docs/` or `.docs/` is one folder per main task: `<reverse-date>-<YYYYMMDD>-<task-number>`. Use the main task's UTC creation date and calculate the eight-digit reverse date as `99999999 - YYYYMMDD`. Assign task numbers within the same parent directory and date starting at `01`, using the next number after the highest existing one and padding to at least two digits.
- Put `00-<PascalCaseKeywords>.md` and its subtasks (`01-<PascalCaseKeywords>.md`, `02-<PascalCaseKeywords>.md`, and so on) in the same folder. For example, `docs/79738780-20261219-01/00-RelayRefactor.md` is the main document for `docs/79738780-20261219-01/01-ReviewRelayLogic.md`. Reuse the folder for the same task and append new subtasks after the highest number. Check for folder and filename collisions, including case-only matches. Never overwrite a collision or renumber existing files. Keep required stable paths such as `README.md` and `overview.md`. Managed knowledge and exports are unchanged. Naming does not grant permission to write or publish.
- For this layout, use `acf doc name --keywords <PascalCase> --title "<title>" --summary "<purpose and key findings>" --json` for `data.frontmatter`, not `data.filename`. Copy the YAML before the heading. Each document has its own UTC `created_at`, independent of the folder date. Keep summaries concise and exclude secrets or unapproved information. Preserve existing front matter when editing. The command does not write files.

- Treat `title`, `kind`, `summary`, and `created_at` as starter fields. Before the closing `---`, tailor `kind` and add only metadata useful for that document's role. Reuse the project's keys and value types across similar documents; otherwise prefer `snake_case` keys. A development plan can use `kind: development-plan`, `status: in-progress`, an `in_progress` list of current work, and `next_priority` for the next actionable item. Keep status current and omit unknown values rather than inventing them. Preserve `created_at` and unrelated metadata. This guidance does not extend ACF-managed note or export schemas.

## Markdown structure and links

When creating or substantially expanding ordinary Markdown under `docs/` or `.docs/`:

1. State the main question the document answers. Treat length as a review signal, not a fixed line, character or token limit. If a short summary no longer fits, or readers must skip unrelated material, look for topics with distinct audiences, reading needs or update cycles.
2. Reuse existing topic documents before creating new ones. Split by purpose, not numbered parts. Keep a continuous argument, procedure or example together if splitting would force readers to switch files repeatedly. For single-file deliverables, use headings and a contents list instead. Respect generator constraints.
3. For a split, retain the stable entry point as a concise overview with goals, key conclusions and relative Markdown links to the details. Give each topic enough context to stand alone and link back to the overview. Summarize and link to one authoritative source instead of duplicating details. Apply naming and metadata rules to each new document.
4. Work only within the authorized scope. Preserve content, metadata and existing references, including section links. Check affected links from each file and make sure each new topic is reachable. If a move would break references you cannot update, keep the original section and propose the change. Do not reorganize unrelated files or ACF-managed records.

## Finish substantive work

The skill itself grants no write authorization. Respect the user's current request, project rules and the installed write scope. An explicit request not to save or publish takes precedence. Do not store secrets, personal data or full conversations.

1. **Private continuity:** When authorized and there is substantive progress, use `acf task checkpoint --goal "<goal>" --yes --json`. Include `--next` only for real unfinished actions. To update a task, use `--task <id> --expected <revision>` and restate all fields to keep. On conflict, reread rather than overwrite or duplicate. Cite only authorized sources actually used. Deduplicate reusable private experience before saving a `memory add` candidate; do not verify or promote it automatically.
2. **Shared knowledge:** Before proposing a write, compare verified changes with same-topic notes under `.acf/knowledge/` using authorized project tools. Private memory search is not shared deduplication. Update the existing topic for a material increment, create a note only for an independent durable contribution, and skip transient results. Preserve valid content, sources, limitations and candidate status.
3. **Publish within scope:** For content appropriate for all project readers, use `acf memory share-new --kind <kind> --title "<title>" --body "<body>" --keywords <PascalCase> --json` or, **only if advertised**, `acf memory share-update --path <project-relative-path> --expected <revision> --body "<complete new body>" --json`. Review the path, text and scope. With authorization covering this write, repeat the same arguments with `--apply <token> --yes`. Verify the resulting path, revision and file. On a stale preview, reread, preserve others' edits and preview again. If disclosure is unclear, facts conflict or a proposal would become policy, defer that item instead of blocking the deliverable.
4. **Respect boundaries:** No direct file writes or duplicate new notes to bypass unavailable updates, node conflicts or failed publication. When migrating Markdown, read and preserve the original scope, open issues and source file, and verify the new file. Changing the deliverable or deleting the original needs separate approval. No implicit run export, commit, push or production action.
5. **Report outcomes:** Summarize completed work, validation and real blockers. For successful ACF writes include checkpoint ID/revision, private memory ID or shared path/revision as applicable. A preview is not a write. A private ID is not a shared document.

## ACF change endnotes

When `acf on` (or `acf init` with instructions) is in effect, end every task's final reply with a horizontal rule (`---` on its own line with blank lines around it) and a bold **ACF change endnotes** label in the reply language. Add numbered entries with the project-relative path first (a working Markdown link when possible, a code-formatted path otherwise), then the operation and a brief explanation. Add a verified line, section or revision when useful. Report only this task's actual changes under `.acf/` or in the active mount's source grants (`data.mount.grants` from `acf status --json` when `ok` and `data.mount.active` are true), not reads, previews or earlier changes. State explicitly when there are no in-scope changes. If grant status is unavailable and could affect the result, report confirmed `.acf/` changes and note the uncertainty. Do not disclose secrets or unapproved paths, scan directories, or broaden permissions to produce the endnotes.

Installing instructions does not attach a mount, enforce policy in the CLI or prove that a host loaded this agreement.
