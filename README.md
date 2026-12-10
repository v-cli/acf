# ACF (Agent Context Forge)

ACF is a local command-line tool for giving a coding agent the project files it needs for a task. You choose which files it may read. ACF returns relevant text with its source paths and fingerprints, and can save a private checkpoint so the next session can tell what changed.

For example, if a task stopped just before a release, the next session can recover the planned next step **and** see whether the release instructions have changed since then. It does not have to trust yesterday's summary.

**Status:** Linux and native Windows alpha, available from source. ACF works with ordinary directories; it does not require Git, an AI provider, or a background service. The CLI does not execute project code. Project operations do not need network access. Ordinary launches are offline by default. In addition to one-time explicit update operations, a user can separately authorize recurring, metadata-only release notices on interactive launches. It returns context to the caller; it cannot tell whether a model read or followed it.

## Portable release candidates (maintainer pilot)

The **ACF portable release candidate** workflow builds separate x86_64 Linux GNU (Ubuntu 22.04 runner) and native Windows MSVC archives. Use **Actions → Run workflow** in the ACF repository for a rehearsal: download and unzip its `release-candidate` artifact. No Release is created for a manual run. A pushed `v<version>` tag matching `python scripts/release.py version` instead creates a **draft** only after both platforms pass. Protect `main`, release tags and workflow changes in repository settings: anyone able to change the trusted workflow on an accepted ref can affect what it signs. The workflow does not publish crates or maintain an update channel.

**Verify before extracting the platform archive or running either installer.** Download `release.json`, its `release.json.sigstore.json` provenance bundle, and the matching archive to a fresh private directory. From a **separately trusted checkout** (not the download), use Python 3 and a trusted GitHub CLI with `gh attestation verify` support. Obtain the expected Cargo version and **full commit SHA independently** from the intended tag or Actions run, never from the files you just downloaded. For example, on Linux:

```sh
python3 scripts/verify_release.py /path/to/download --version "$VERSION" --commit "$COMMIT" --target x86_64-unknown-linux-gnu
```

For Windows select `x86_64-pc-windows-msvc`; omit `--target` to check both archives. For a manual **main-branch rehearsal only**, add `--rehearsal` using the version at that run's `headSha`. Never retry a failed tag verification in rehearsal mode. Verification requires a successful GitHub/Sigstore attestation for the exact ACF workflow, source ref and commit on a GitHub-hosted runner, followed by size and SHA-256 checks against the signed manifest. A nonzero exit means **do not install**. Use the unchanged verified archive. Older unsigned pilot artifacts are intentionally rejected.

This scheme trusts GitHub Actions OIDC and Sigstore's trust roots, not a public key shipped alongside the download. GitHub CLI may need network access to refresh trusted verification material. `SHA256SUMS` alone proves neither identity nor provenance. This is not OS-level executable signing, an assertion that a release is the latest, or authorization to auto-install. No long-lived release secret is required.

Extract the matching `.tar.gz` or `.zip` to a fresh directory. From that directory run one of the following; neither installer needs Cargo, network access or administrator rights:

```sh
sh ./install.sh "$HOME/.local/opt/acf-candidate"
"$HOME/.local/opt/acf-candidate/acf" --version
```

```powershell
.\install.ps1 -InstallDir "$env:LOCALAPPDATA\Programs\acf-candidate"
& "$env:LOCALAPPDATA\Programs\acf-candidate\acf.exe" --version
```

The destination must be **new**. Both installers refuse to overwrite an existing directory, and do not register a package or change PATH. Run the installed executable directly or add its directory to your user PATH. To uninstall the candidate, remove just that install directory and any PATH entry you added; leave your project, data and cache alone. These portable installations are **unmanaged**. They cannot be upgraded in place by ACF. Installing ACF does not enable startup checks.

### Check for a newer version (explicit, read-only)

Run `acf update --check` or `acf update --check --json` from any directory. This invocation authorizes only an anonymous HTTPS metadata query to `api.github.com/repos/v-cli/acf/releases`. It needs no mount, project files, GitHub login or updater cache. No release asset is downloaded, verified or installed. No project path or command arguments are sent, proxies and redirects are not followed, and no source override is supported. Bare `acf update` returns an argument error without going online.

Selection uses Cargo SemVer precedence on published `v<SemVer>` tags. Stable builds skip prereleases; preview builds consider both. `data.status` is `updateAvailable`, `upToDate`, or `noEligibleRelease` (including an empty listing); `installed` is always `false`. Transport errors, rate limits, invalid metadata or an incomplete bounded scan are errors, not evidence that you are up to date. JSON uses the existing `acf/1.0` envelope and a nonzero exit on error. In `capabilities`, `network: true` describes the whole binary, `networkByDefault: false` preserves default-off behavior, and only `update --check`, `update --from` (verification may refresh trust data) and `update --online` declare `requiresNetwork: true`. Agents must not initiate these operations without an explicit request.

### Optional interactive release notices (default: off)

`acf update --reminders status` reads your saved preference. **Only `acf update --reminders on --yes` authorizes recurring background network checks.** The setting command itself is offline. Enable it from a working directory and project outside the user state tree (neither may contain that tree). `--check`, installation, and `--online --yes` do not grant this permission. Revoke it with `acf update --reminders off` (also clears cached notices and invalidates outstanding refresh tickets). A request already in flight may finish, but its result cannot repopulate the cache after revocation. `VCLI_NO_UPDATE_CHECK=1` temporarily suppresses both output and implicit checks without changing consent or explicit update commands.

With consent, an interactive command reads a small per-version cache and can print one line on **stderr**. A cold/stale cache may schedule one short-lived background process; the command does not wait for GitHub. Successful results last 24 hours, failures back off for one hour, and previously verified notices expire after seven days. For a new version the helper verifies the official tag, commit and signed platform manifest **without requesting the archive**. No confirmation prompt, installation or background service. Missing tools, bad signatures or network failures never fail your command. Use `acf update --check` for an immediate read-only answer.

The helper does not inherit your shell PATH, credentials, proxy configuration, project arguments or working directory. Positive notices require a standard installation of Python 3.9+ and `gh` (`/usr/bin` or `/usr/local/bin` on GNU/Linux x64; conventional Program Files/per-user Python 3 directories and Program Files/GitHub CLI on Windows x64). Nonstandard tool locations can mean no notice. CI, any redirected standard stream, `--json`, `--non-interactive`, help, version, capabilities and all explicit update commands skip the startup mechanism. So do isolated runs with `ACF_DATA_HOME` or `ACF_CACHE_HOME` set. Consent and verified metadata live in a dedicated `release-notices/notices.sqlite` in the default OS user ACF data directory, never in a mount, the project config, or a redirected ACF storage root. Status/off on a fresh system create no state.

### Online upgrade (existing tag-based managed installations only)

Run `acf update --online --yes` through the installed launcher, or append `--json` for automation. These two flags authorize **one** discovery, download and installation; they do not enable startup checks. Neither bare `update`, `update --yes` nor `update --online` alone grants permission. `--check` cannot be combined with an installation. To inspect the channel before deciding, run `acf update --check` separately.

The updater confirms the active generation and tag-mode receipt **before contacting GitHub**. If no newer eligible release exists it reports `installed: false` and makes no change. Otherwise it resolves the selected published tag (including annotated tags) to a commit in `v-cli/acf`. It verifies `release.json` and `release.json.sigstore.json` against that workflow, tag and commit **before requesting the archive**, then checks the signed filename, size and SHA-256 and stages the native binary before switching. It does not follow download URLs from release JSON, use a custom feed or install an older version if assets are missing. Failures return nonzero and leave the current generation active. Cargo, portable and rehearsal installs are not eligible. Online upgrades require the same trusted Python/`gh` tools as local upgrades and direct HTTPS access. `acf update --rollback --yes` remains offline.

### Managed installation, local upgrade and rollback

Start with a **separately trusted** ACF binary with this feature (e.g. build a reviewed checkout with `cargo build --locked --release`). Do not execute a program, installer or verifier from an unverified download. Obtain `$VERSION` and the full `$SHA` independently from the intended tag; place `release.json`, `release.json.sigstore.json` and this host's untouched `.tar.gz`/`.zip` together in `$BUNDLE`. The first install requires a **new absolute directory** under an existing private user-owned directory on a local filesystem (fixed local drive with user-only ACL on Windows). No elevation, automatic PATH edits or project access. Use a trusted PATH with Python 3.9+ (`python3` or Windows `python.exe`) and `gh` supporting `attestation verify`; do not include untrusted tools.

```sh
# Initial install: invoke the trusted bootstrap, not the extracted candidate.
"$TRUSTED_ACF" update --install-root "$ROOT" --from "$BUNDLE" --to "$VERSION" --commit "$SHA" --yes
"$ROOT/bin/acf" --version
# Later: explicitly choose a newer local signed version and its independently known commit.
"$ROOT/bin/acf" update --from "$NEXT_BUNDLE" --to "$NEXT_VERSION" --commit "$NEXT_SHA" --yes
"$ROOT/bin/acf" update --rollback --yes
```

Use `bin/acf.exe` on Windows. Add **only** `<root>/bin` to PATH if desired. `--json` works on each operation. Manual Actions runs use a separate rehearsal root: pass `--rehearsal` on **all three** operations, using the run head SHA. Never use this flag for a tag installation. The bootstrap doesn't adopt old portable installs, Cargo or system binaries. A local bundle has to include the signed managed launcher; older portable-only archives are not eligible.

The updater verifies a bounded private copy of the manifest, attestation and archive. It extracts only the two expected executables, checks the new `acf --version` and switches one `active` record under an exclusive update lock. It does not overwrite the launcher or any running executable. The previous generation is retained; rollback checks its hashes and runs its version check without `gh` or network. Failed verification, failed smoke, an in-use lock or failed activation leaves the old version active. An interrupted operation may leave an inactive generation or partial first-install directory. No automatic cleanup, launcher migration or power-loss recovery is promised. To uninstall, close running ACF processes, remove only this dedicated install root and its optional PATH entry. Leave all project files and ACF data/cache alone.

## Install from source

From the directory containing this README, use a Rust toolchain with edition 2024 support and a C compiler for bundled SQLite:

```sh
cargo install --locked --path .
acf --version
acf -h
```

On Windows, use the Rust MSVC toolchain and install Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK. Run the same commands in PowerShell (no WSL required); Cargo installs `acf.exe`.

If `acf` is not on your `PATH`, use the `bin` directory printed by Cargo. To explore without installing, run `cargo run --locked -- capabilities --json`. Cargo may need to download dependencies on the first build; once cached, you can build with `--offline`.

## Try it: resume a task after its instructions change

On Linux this example uses a shell and `jq` to extract values from JSON. Run all three blocks in the same shell. For PowerShell, use the equivalent example below. The project, private data, and cache stay in a fresh temporary directory.

**1. Choose a source.** `inspect` suggests files without granting access. An *external mount* lets ACF remember your grants without adding anything to the project.

```sh
demo=$(mktemp -d)
mkdir "$demo/project"
export ACF_DATA_HOME="$demo/data" ACF_CACHE_HOME="$demo/cache"
cd "$demo/project"
printf '%s\n' 'Release checklist: run the unit tests.' > README.md

acf inspect --json
preview=$(acf node attach --external --source README.md --json)
printf '%s\n' "$preview" | jq '.data'
```

**2. Approve the preview, then request context.** If the project and source shown above are correct, apply the token to the same command. `context build` returns text; `context explain` reports why it was selected without returning the file body.

```sh
token=$(printf '%s\n' "$preview" | jq -er '.data.preview_token')
acf node attach --external --source README.md --apply "$token" --yes --json
acf context build --goal 'Review the release checklist' --json \
  | jq '.data.bundle.fragments[] | {source, reason, text}'
```

**3. Save a checkpoint and change the source.** The checkpoint records the next step and the version of `README.md` that informed it. Resuming the task is a read-only operation.

```sh
task=$(acf task checkpoint --goal 'Prepare a release' --next 'Run the unit tests' \
  --source README.md --yes --json | jq -er '.data.task_id')
printf '%s\n' 'Release checklist: run the unit and integration tests.' > README.md
acf task resume "$task" --json | jq '.data | {needs_review, source_review}'
```

Expect `needs_review: true` and `state: "changed"` for `README.md`. ACF has not run either test suite or rewritten the checkpoint. When done, leave the demo directory and `unset ACF_DATA_HOME ACF_CACHE_HOME` before working on a real project. You can then discard the temporary directory.

<details>
<summary>Run the same demo in PowerShell</summary>

```powershell
$demo = Join-Path $env:TEMP ('acf-demo-' + [guid]::NewGuid())
$project = Join-Path $demo 'project'
New-Item -ItemType Directory -Path $project | Out-Null
$env:ACF_DATA_HOME = Join-Path $demo 'data'
$env:ACF_CACHE_HOME = Join-Path $demo 'cache'
Set-Content -LiteralPath (Join-Path $project 'README.md') -Encoding ascii 'Release checklist: run the unit tests.'

acf --project $project inspect --json
$preview = acf --project $project node attach --external --source README.md --json | ConvertFrom-Json
$preview.data | ConvertTo-Json -Depth 8
# Continue only after reviewing the preview above.
acf --project $project node attach --external --source README.md --apply $preview.data.preview_token --yes --json
acf --project $project context build --goal 'Review the release checklist' --json

$checkpoint = acf --project $project task checkpoint --goal 'Prepare a release' --next 'Run the unit tests' --source README.md --yes --json | ConvertFrom-Json
Set-Content -LiteralPath (Join-Path $project 'README.md') -Encoding ascii 'Release checklist: run the unit and integration tests.'
acf --project $project task resume $checkpoint.data.task_id --json
```

When done, remove the two environment overrides (`Remove-Item Env:ACF_DATA_HOME,Env:ACF_CACHE_HOME`) and discard the temporary directory.

</details>

## Use ACF on a project

Run from the project root, or pass `--project /path/to/project`. ACF does not silently select a parent project.

```sh
acf init                   # show setup help; no writes
acf init --preview --json  # inspect the proposed declaration, grants, and instructions
acf init --yes             # initialize, register a local mount, and install project instructions
# To apply only a reviewed preview: acf init --apply <token> --yes
acf status --json          # review the current grants
```

`acf init` grants read access to `README.md`, `docs/`, and `.docs/`, even if they do not exist yet. It does not create those paths or scan the directories. It also installs the managed block in `AGENTS.md`, just like `acf on`, without changing an existing persistence policy. Use `acf init --no-instructions --yes` to leave the instruction file untouched. If applying a reviewed preview with `--no-instructions`, pass the flag both times. Select a specific file in a granted directory with `acf context build --goal "Review the project docs" --path docs/overview.md`. Directory grants cover eligible text files (including subdirectories) on demand; hidden subpaths, credential paths, and links remain excluded. `index` tracks only individually granted files.

To add a grant, keep the grants you still need, including existing `--rule` entries. For example, on a freshly initialized project with `Cargo.toml`:

```sh
acf node attach --source README.md --source docs/ --source .docs/ --source Cargo.toml --json
```

Review the replacement list, then repeat the command with `--apply <token> --yes`. For a custom initial grant list, use `acf node init` and `acf node attach` separately; both require reviewed tokens to write. `acf init` never replaces an existing mount or takes over an unrecognized `.acf/`.

- **Select sources:** `--source` makes a file eligible for retrieval. `--rule` makes an individual file mandatory: ACF reports an error if it cannot read the rule or fit it in the budget. Reattaching replaces the whole grant list. The budget is measured in UTF-8 bytes, not model tokens.
- **Route by task:** An optional `.acf/routes.toml` can match goal text to sources. For example, a release task can require `docs/release.md`. The routing file needs its own grant and each target must already be covered by a file or directory grant; a route cannot grant itself access. For goals in other languages, define project-specific triggers or select a granted file with `context build --path`.
- **Resume work:** `task resume <id>` checks the checkpoint's sources against the current files. To replace a checkpoint, supply `--task <id> --expected <revision>` and the full state you want to retain. A stale revision is rejected rather than overwriting another session's progress.
- **Remember or share:** `memory add` saves a private candidate. `memory verify-quote` can check whether a fact's body occurs verbatim in a granted file; it does not verify an interpretation. `memory share-new` creates a separate project Markdown note after review. `run export` shares an approved summary of a run, not its private action text or evidence paths.
- **Detach:** Preview `node detach`, then apply it to disable the mount. Detaching does not delete project documents or local records.

Use `acf <command> -h` for arguments and `acf capabilities --json` for the operations supported by your binary. An agent can use the same CLI; `acf resource skill` shows the bundled instructions without installing a global hook.

### Install or remove project instructions (optional)

`acf init` installs the block by default. To manage it separately, use `acf on` to install or `acf off` to remove the **English instruction block**, not ACF itself. Neither command attaches or detaches a mount, changes source grants, modifies task history, nor proves that a host loaded the file. No mount is required. Node operations never install the block implicitly.

```sh
acf on                      # preview installation and ask for confirmation
acf off                     # preview removal and ask for confirmation
acf instructions status --json
```

When both input and output are terminals, review the path, `change`, `before`, and `after` (the block, not the entire file). Enter `y` or `yes` to apply, or press Enter to cancel. If the target state is already satisfied, ACF does not prompt or rewrite the file.

With `--json` or redirected input or output, `on` and `off` only preview by default (`applied: false`). Use `--yes` to generate and apply a fresh preview without prompting, or supply the token from a previous preview to apply only that exact change:

```sh
acf on --json                        # preview only
acf on --yes --json                  # install without prompting
acf off --json                       # preview removal only
acf off --yes --json                 # remove without prompting
acf off --apply "$removal_token" --yes --json  # apply only the reviewed removal
```

If the file changes after the preview, ACF will not silently overwrite it. The lower-level `acf instructions install` and `acf instructions remove` commands still require both `--apply <token>` and `--yes` to write.

By default a new install authorizes **no persistence**. Choose a standing instruction explicitly with `acf on --policy private` (checkpoints and private candidates) or `--policy shared` (also reviewed, evidence-backed project candidate notes). Use the same `--policy` when applying a token. Repeat installation without a policy to retain the current choice; pass `--policy read-only` to withdraw standing write authorization. These are agent instructions, not access controls. Project approvals, explicit user restrictions and runtime checks still apply. Detailed procedures are bundled in `acf resource skill --json`.

ACF creates `AGENTS.md` if absent, or uses the existing case spelling (for example `agents.md`; not all hosts recognize it). Ambiguous filenames are rejected. It inserts a versioned block before the body, after any UTF-8 BOM and YAML front matter, without reformatting other bytes. You can edit the text between the markers directly. Status reports a valid edited v4 or v5 block as `customized`, and running `acf on` again preserves your edits. To change the policy or remove a customized block, edit the file directly; ACF will not overwrite or delete your text. Malformed markers and edited legacy blocks require manual review (`modified`). Removal of an intact block deletes a file only when ACF created it and the file contains nothing else. Only bounded (128 KiB), single-link regular UTF-8 text files are supported. Edits to existing files are in place, not crash-atomic; Linux locks are advisory. Avoid simultaneous edits during apply.

Installing the binary alone does not change a project's naming behavior. `acf on` writes the full naming rule below into `AGENTS.md` under **New Markdown filenames**; the host must load the file for the agent to see it. Preview and apply `acf on` again to upgrade an intact v1–v4 block to v5 while retaining its persistence policy. New `AGENTS.md` files start with YAML front matter; existing front matter is preserved. The v5 marker omits the digest and the default `read-only` label; approval for persisting records is separate from editing the file. `acf instructions status --json` reports `block_version`.

### Name new project documents

For a new Markdown document under `docs/` or `.docs/` (including subdirectories), use the same filename convention as `.acf/knowledge/`:

```sh
acf doc name --keywords ReleaseChecklist --title 'Release checklist' \
  --summary 'What to verify before publishing a release.' --json
# With a known UTC creation date:
acf doc name --keywords NameRules --created-date 20261114 --json
# data.filename: 79738885-NameRules-20261114.md
```

Use `data.filename` in the intended directory. The format is `<reverse-date>-<PascalCaseKeywords>[-<collision-key>]-<YYYYMMDD>.md`, where the reverse date is `99999999 - YYYYMMDD`, padded to eight digits. It defaults to today's UTC date, so sorting by filename puts newer creation dates first. Titles and content do not have to be in English.

Copy `data.frontmatter` to the very first line of the new file, before its Markdown heading. It includes `title`, `kind`, `summary`, and the same UTC creation date used in the filename. Supply `--title` and `--summary` for a meaningful preview; without them the title defaults to the keywords and the summary is `null`. The command needs no mount and does not check for collisions, create directories or write files. Check the destination for case-insensitive collisions before creating a file. If it is the same document, update it in place; for a distinct one, refine the keywords or supply `--collision-key <short-lowercase-alphanumeric-key>`. Do not overwrite on collision. Existing files and required stable names such as `README.md` and `overview.md` stay unchanged.

### Front matter in ACF-generated Markdown

New shared notes, exported run reports, and new `AGENTS.md` files start with YAML front matter containing `title`, `kind`, and `summary`. Notes and reports keep their existing type-specific metadata, such as revision, visibility, and outcome. The summary is a short excerpt of the reviewed note body or public run summary and is visible in the write preview. No private task context is added. Existing files are not bulk migrated.

### Update a shared note (Windows only)

Use `memory share-update` to replace the **entire body** of an existing shared candidate. The project needs an active, non-external mount. Use the project-relative long path under `.acf/knowledge/{facts,decisions,experiences,procedures}/` and the note's current `revision`. Only the front matter format emitted by `memory share-new` is supported (LF or CRLF); unfamiliar fields, verified notes, and notes from another node are rejected. The update preserves the title, ID, creation time, node, and candidate status. It refreshes the front-matter summary from the new body, adding one to legacy notes that do not have it. It does not modify private memory.

```powershell
$note = '.acf/knowledge/facts/<existing-file>.md'
$argsForNote = @('memory', 'share-update', '--path', $note, '--expected', '1', '--body', 'The complete replacement body.')
$preview = acf @argsForNote --json | ConvertFrom-Json
if (-not $preview.ok) { throw $preview.error.message }
$preview.data.details | Format-List update, expected, revision, before, after
# Apply only after reviewing the path and both complete bodies.
acf @argsForNote --apply $preview.data.preview_token --yes --json
```

A revision mismatch or a file edit after preview (even without a revision bump) prevents the update. Re-read the file, merge the text you want to keep, and preview again. ACF checks the file and re-compares its original contents under an exclusive handle before writing. It tries to restore the original if writing or syncing fails. The update is in place, **not atomic** across a process crash or power loss.

## Where the data lives

| Location | Contents |
| --- | --- |
| Project repository | The optional `.acf/node.toml` declaration and Markdown you explicitly share. `AGENTS.md` is left alone unless you explicitly install or remove the managed instruction block. |
| User data directory | Local mount registrations, private knowledge, task checkpoints, and run records. Each working copy has its own state. |
| User cache directory | Rebuildable source fingerprints. Clearing the cache does not erase a checkpoint. |

Run `acf paths --json` to see the actual locations. `ACF_DATA_HOME` and `ACF_CACHE_HOME` can override them separately; choose absolute, non-overlapping paths outside the project and the installation directory. On Windows the defaults are `%LOCALAPPDATA%\v-cli\acf\data` and `%LOCALAPPDATA%\v-cli\acf\cache`. For overrides, prefer directories that do not exist yet so ACF can create them with private permissions. Existing storage must have access limited to the current user, SYSTEM, and local Administrators, including permissions inherited by new database files. ACF does not change existing permissions.

Cloning a repository copies its committed Markdown, **not** private task history. Do not pass secrets in command arguments: your shell or process list may retain them.

## Development and limits

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
# Linux only: exercise an installed binary in a disposable project (requires jq).
scripts/smoke-installed.sh "$(command -v acf)"
```

This release supports a single project at a time. The Windows target is Windows 10 version 1803 or later and Windows 11. Project and storage paths must be on local fixed NTFS drives, without network shares, reparse points (including junctions and symlinks), or case-sensitive directories. Use `/` and long file names for project-relative source grants. Alpha.1 Windows mount identities are recognized on read when their volume and directory IDs still match. This does not rewrite the registry, reset grants, or create another mount.

ACF does not listen to conversations, synchronize memory across projects, or provide a full backup and restore workflow. Keep independent backups of important records.

License: [Apache-2.0](LICENSE).
