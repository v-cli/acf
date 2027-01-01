- Treat `title`, `kind`, `summary`, and `created_at` from `data.frontmatter` as the baseline, not the complete metadata. Tailor `kind` and add fields that serve the document's purpose before the closing `---`. Reuse the project's existing keys, value types, and status vocabulary across similar documents so people and tools can compare them. If there is no convention, use concise `snake_case` keys.
- For ordinary project documents with `status: in-progress`, append the verified completed and total work item counts on the same line (for example, `status: in-progress (3/9)`). Count completed items against the same set of planned items, and update the counts when completion or scope changes. When either count is unknown, keep `status: in-progress` without a suffix; do not estimate. Other statuses do not take this suffix.
- For a development plan, record the current `status` and the next actionable `next_priority` when known. Use `in_progress` for work actually under way when that adds useful detail. For example, extend the starter mapping like this (replace `kind` rather than adding a duplicate key):

  ```yaml
  kind: development-plan
  status: in-progress (3/9)
  in_progress:
    - "Implement the metadata guidance."
  next_priority: "Verify the upgrade preserves customized instructions."
  ```

- Pick other fields only when useful: a decision can use a status such as `proposed`, `accepted`, or `superseded`; a report can record `outcome` and reviewed `evidence`. Keep values short, factual, and safe for project readers. Omit unknown or irrelevant values instead of inventing progress, owners, or deadlines. On edits, preserve unrelated fields and `created_at`; update lifecycle metadata only when the underlying facts change. These additions apply to ordinary project documents, not to ACF-managed knowledge or export schemas.
