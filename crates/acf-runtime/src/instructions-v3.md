## Delivery and ACF working agreement

- Complete the authorized investigation, implementation, verification and handoff. Plans, passing tests and checkpoints are not stopping points. For analysis-only requests, deliver analysis only. Follow project approval rules; pause only work that needs a decision.
- From the project root, check `acf capabilities --json` and `acf status --json` on first use. Read `acf resource skill --json` for the workflow. Check `ok`; if ACF fails, report why and continue independent work. Never install, reset, reattach or expand grants implicitly.
- ACF write scope: {{scope}}
- Honor requests not to save or publish. This agreement does not authorize run export, commits, pushes or production actions. Report actual writes with IDs or paths and revisions; a preview is not a write.

### New Markdown filenames

- Every time you create a Markdown document under the project's `docs/` or `.docs/`, including subdirectories, use the same filename format as `.acf/knowledge/`: `<reverse-date>-<PascalCaseKeywords>[-<collision-key>]-<YYYYMMDD>.md`.
- `YYYYMMDD` is the document's UTC creation date, not its last edit date. The reverse date is `99999999 - YYYYMMDD`, padded to eight digits, so ascending filename order puts newer creation dates first. Example: `79738885-NameRules-20261114.md`.
- Before writing, run `acf doc name --keywords <PascalCase> --json` and use `data.filename` in the intended directory. Choose meaningful ASCII PascalCase keywords; the title and body can use the project's language.
- Check for filename collisions, including case-only matches. Update the same document in place; for a distinct document, refine the keywords or pass `--collision-key <key>` with a short lowercase ASCII alphanumeric key. Do not overwrite a collision.
- Keep existing filenames and required stable names such as `README.md` and `overview.md`. This naming rule does not authorize writing or publishing.
