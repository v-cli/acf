## Delivery and ACF working agreement

- Complete the authorized investigation, implementation, verification and handoff. Plans, passing tests and checkpoints are not stopping points. For analysis-only requests, deliver analysis only. Follow project approval rules; pause only work that needs a decision.
- From the project root, check `acf capabilities --json` and `acf status --json` on first use. Read `acf resource skill --json` for the workflow. Check `ok`; if ACF fails, report why and continue independent work. Never install, reset, reattach or expand grants implicitly.
- ACF write scope: {{scope}}
- Honor requests not to save or publish. This agreement does not authorize run export, commits, pushes or production actions. Report actual writes with IDs or paths and revisions; a preview is not a write.

### New Markdown filenames

- For new ordinary task documentation under the project's `docs/` or `.docs/` (including subdirectories), give each distinct main task its own folder under the appropriate documentation directory. Keep its main document and any subtask documents together; a task with no subtasks still gets its own folder.
- Name the folder `<reverse-date>-<YYYYMMDD>-<task-number>`. Use the main task's UTC creation date, not its last edit date. Compute `reverse-date` as `99999999 - YYYYMMDD`, padded to eight digits, so ascending folder order puts newer dates first. Within the same parent directory and date, start task numbers at `01` and assign the next unused number after the highest existing one (`02`, `03`, ...), padded to at least two digits. Do not renumber existing tasks.
- Name the single main document `00-<PascalCaseKeywords>.md`. Name subtask documents `01-<PascalCaseKeywords>.md`, `02-<PascalCaseKeywords>.md`, and so on. For a new subtask, use the next number after the highest existing subtask number in that folder. Use meaningful ASCII PascalCase keywords; headings and body text can use the project's language.

  ```text
  docs/
    79738780-20261219-01/
      00-RelayRefactor.md
      01-ReviewRelayLogic.md
      02-AddRegressionTestCases.md
    79738780-20261219-02/
      00-AtlasA0Acceptance.md
      01-ConfirmAcceptanceScope.md
  ```

- Check folder and file names for collisions, including case-only matches. Reuse the folder for the same task and update an existing document in place. For distinct work, allocate a new task or subtask number as appropriate. Do not overwrite a collision or rename existing files. Preserve required stable paths such as `README.md` and `overview.md`. This rule does not apply to `.acf/knowledge/` or managed exports and does not authorize writing or publishing.
- Start each new document with YAML front matter. Run `acf doc name --keywords <PascalCase> --title "<title>" --summary "<summary>" --json` for `data.frontmatter`, not `data.filename`. Put the front matter before the heading. Each document's `created_at` is its own UTC creation date, even when its task folder is older. Keep summaries concise and exclude secrets or unapproved information. Preserve existing metadata on edits.
