# ACF (Agent Context Forge)

ACF is a local command-line tool for giving a coding agent the project files it needs for a task. You choose which files it may read. ACF returns relevant text with its source paths and fingerprints, and can save a private checkpoint so the next session can tell what changed.

For example, if a task stopped just before a release, the next session can recover the planned next step **and** see whether the release instructions have changed since then. It does not have to trust yesterday's summary.

**Status:** Linux and native Windows alpha, available from source. ACF works with ordinary directories; it does not require Git, an AI provider, or a background service. The CLI does not execute project code. Project operations do not need network access. Ordinary launches are offline by default. In addition to one-time explicit update operations, a user can separately authorize recurring, metadata-only release notices on interactive launches. It returns context to the caller; it cannot tell whether a model read or followed it.

## Portable release candidates (maintainer pilot)

The **ACF portable release candidate** workflow builds separate x86_64 Linux GNU (Ubuntu 22.04 runner) and native Windows MSVC archives. Use **Actions → Run workflow** in the ACF repository for a rehearsal: download and unzip its `release-candidate` artifact. No Release is created for a manual run. A pushed `v<version>` tag matching `python scripts/release.py version` instead creates a **draft** only after both platforms pass. Protect `main`, release tags and workflow changes in repository settings: anyone able to change the trusted workflow on an accepted ref can affect what it signs. The workflow does not publish crates or maintain an update channel.

**Maintainer signing gate.** For tag-triggered releases, set the repository Actions variable `ACF_RELEASE_SIGNING_KEY` to the raw `ssh-ed25519` public key registered as a GitHub **Signing Key**. Never put the private key in Actions. The workflow requires an annotated tag and its target commit to be signed by that key, and the target to be on `main`; verification fails before building if the key is missing or a signature does not match. Protect `main`, the workflow and the variable, and restrict who can create version tags or publish Releases. This check does not prevent a maintainer from publishing manually; publish only the draft created by the successful tag workflow. Manual rehearsals still run without a signed tag.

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

Selection uses Cargo SemVer precedence on published `v<SemVer>` tags. Stable builds skip prereleases; preview builds consider both. `data.status` is `updateAvailable`, `upToDate`, or `noEligibleRelease` (including an empty listing); `installed` is always `false`. Transport errors, rate limits, invalid metadata or an incomplete bounded scan are errors, not evidence that you are up to date. JSON uses the existing `acf/1.0` envelope and a nonzero exit on error. In `capabilities`, `network: true` describes the whole binary and `networkByDefault: false` preserves default-off behavior. `update --check`, `update --from` (verification may refresh trust data), `update --online`, and the two upgrade forms with `--migrate-data` declare `requiresNetwork: true`. Agents must not initiate these operations without an explicit request.

For an existing managed installation whose current CLI supports the flag, add `--migrate-data` to an approved `acf update --online --yes` or `acf update --from … --yes` upgrade to also authorize copying old default data. Close other ACF clients first. The updater checks the legacy source before upgrading, then revalidates and copies it only after the new executable is active. Read `data.data_migration` separately from the installation result: `migrated` confirms the copy, while `blocked`, `custom_paths`, `destination_exists`, `no_legacy_data` or `no_upgrade` report why no copy was made. A blocked migration does not roll back the successful binary upgrade. If the old CLI does not support the flag, upgrade normally and use the standalone migration below.

### Optional interactive release notices (default: off)

`acf update --reminders status` reads your saved preference. **Only `acf update --reminders on --yes` authorizes recurring background network checks.** The setting command itself is offline. Enable it from a working directory and project outside the user state tree (neither may contain that tree). `--check`, installation, and `--online --yes` do not grant this permission. Revoke it with `acf update --reminders off` (also clears cached notices and invalidates outstanding refresh tickets). A request already in flight may finish, but its result cannot repopulate the cache after revocation. `VCLI_NO_UPDATE_CHECK=1` temporarily suppresses both output and implicit checks without changing consent or explicit update commands.

With consent, an interactive command reads a small per-version cache and can print one line on **stderr**. A cold/stale cache may schedule one short-lived background process; the command does not wait for GitHub. Successful results last 24 hours, failures back off for one hour, and previously verified notices expire after seven days. For a new version the helper verifies the official tag, commit and signed platform manifest **without requesting the archive**. No confirmation prompt, installation or background service. Missing tools, bad signatures or network failures never fail your command. Use `acf update --check` for an immediate read-only answer.

The helper does not inherit your shell PATH, credentials, proxy configuration, project arguments or working directory. Positive notices require a standard installation of Python 3.9+ and `gh` (`/usr/bin` or `/usr/local/bin` on GNU/Linux x64; conventional Program Files/per-user Python 3 directories and Program Files/GitHub CLI on Windows x64). Nonstandard tool locations can mean no notice. CI, any redirected standard stream, `--json`, `--non-interactive`, help, version, capabilities and all explicit update commands skip the startup mechanism. So do isolated runs with `ACF_DATA_HOME` or `ACF_CACHE_HOME` set. Consent and verified metadata live in `~/.acf/data/release-notices/notices.sqlite` on Linux (the same relative path under the user profile on Windows), never in a mount, the project config, or a redirected ACF storage root. Status/off on a fresh system create no state.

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

The updater verifies a bounded private copy of the manifest, attestation and archive. It extracts only the two expected executables, checks the new `acf --version` and switches one `active` record under an exclusive update lock. It does not overwrite the launcher or any running executable. The previous generation is retained; rollback checks its hashes and runs its version check without `gh` or network. Failed verification, failed smoke, an in-use lock or failed activation leaves the old version active. An interrupted operation may leave an inactive generation or partial first-install directory. No automatic cleanup, launcher migration or power-loss recovery is promised. Fresh non-rehearsal managed installs try to initialize the user resource folders, unless ACF storage overrides are set, and report the result separately under `data.user_resources`; they do not migrate legacy data. To uninstall, close running ACF processes, remove only this dedicated install root and its optional PATH entry. Leave all project files and ACF data/cache alone.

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
# Linux: optionally create the first overview and prepare version tracking in the same setup.
acf init --with-overview --prepare-versions --yes
acf status --explain       # diagnose the declaration, mount, and instructions together
acf status --runtime       # activation, policy, host uncertainty and local snapshot status
acf status --json          # review the full current grant list
```

`acf status --explain` is a read-only report: it distinguishes an absent, active, detached, conflicting, or unavailable local mount; summarizes grants only for an identity-checked active mount; and reports whether the instruction block is installed without claiming that a host loaded it. It does not open private records, read granted source files, write a project summary, or run optional startup update notices. An unrecognized `.acf/` is never treated as an uninitialized project. With `--explain --json`, `ok: true` means a report was produced, even if a check reports `conflict` or `unavailable`; inspect the individual states and `next_steps`. The original `acf status --json` output and errors are unchanged.

**Linux setup with an overview.** Use `acf init --with-overview --prepare-versions --preview --json` for a single plan, then repeat the same options with `--apply <token> --yes`. `--with-overview` creates `.acf/local/overview.md` using the exact English aggregate preview. It does not replace existing files; Git projects must exclude `/.acf/local/` and keep the destination untracked. Check synchronization and backup settings even outside Git. `--prepare-versions` only prepares revocation tracking in the local registry; it is independent of the overview and does not authorize publishing. Both options are optional; plain `acf init --yes` keeps minimal behavior. Existing mounts should use `acf overview --write-view` and `acf overview --prepare-versions` as needed, not reinitialize.

After applying, check `data.local_overview.state` (when selected) as well as `data.applied`. If the mount was initialized but the snapshot is `failed` or `unknown`, inspect `acf snapshot review overview --json` before retrying the view on its own. The registry and the filesystem are not one transaction. A successful fixed snapshot is point-in-time, not a subscription. Initialization does not create private records, install a host adapter, grant ongoing capture or automatic publishing, or share Markdown. Tasks, runs and private memory candidates are stored in the mount's private database outside the working tree; use `acf overview --json` or the per-kind list commands to inspect them. Only separately approved shared memory and run exports write record content under `.acf/`.

**Only `.acf/node.toml` after minimal setup?** This is the minimal declaration, not an activity log. Use `acf status --runtime --json` for a read-only explanation and next steps. This report does not open private records. On Linux it also checks the fixed local overview on an active declared mount. `intact` is not a freshness check. CLI-only host event and automatic saving states are `unknown`: check the active host session separately. Use `acf overview --json` for actual private counts. Interactive `acf on` now offers an optional one-time English snapshot on supported mounts, even if the instruction block is unchanged. No additional write is authorized by `--yes`.

`acf init` grants read access to `README.md`, `docs/`, and `.docs/`, even if they do not exist yet. It does not create those paths or scan the directories. It also installs the managed block in `AGENTS.md`, just like `acf on`, without changing an existing persistence policy. Use `acf init --no-instructions --yes` to leave the instruction file untouched. If applying a reviewed preview with `--no-instructions`, pass the flag both times. Select a specific file in a granted directory with `acf context build --goal "Review the project docs" --path docs/overview.md`. Directory grants cover eligible text files (including subdirectories) on demand; hidden subpaths, credential paths, and links remain excluded. `index` tracks only individually granted files.

To add a grant, keep the grants you still need, including existing `--rule` entries. For example, on a freshly initialized project with `Cargo.toml`:

```sh
acf node attach --source README.md --source docs/ --source .docs/ --source Cargo.toml --json
```

Review the replacement list, then repeat the command with `--apply <token> --yes`. For a custom initial grant list, use `acf node init` and `acf node attach` separately; both require reviewed tokens to write. `acf init` never replaces an existing mount or takes over an unrecognized `.acf/`.

- **Select sources:** `--source` makes a file eligible for retrieval. `--rule` makes an individual file mandatory: ACF reports an error if it cannot read the rule or fit it in the budget. Reattaching replaces the whole grant list. The budget is measured in UTF-8 bytes, not model tokens.
- **Route by task:** An optional `.acf/routes.toml` can match goal text to sources. For example, a release task can require `docs/release.md`. The routing file needs its own grant and each target must already be covered by a file or directory grant; a route cannot grant itself access. For goals in other languages, define project-specific triggers or select a granted file with `context build --path`.
- **Resume work:** `task resume <id>` checks the checkpoint's sources against the current files. To replace a checkpoint, supply `--task <id> --expected <revision>` and the full state you want to retain. A stale revision is rejected rather than overwriting another session's progress. Source builds advertising `task amend-next` can instead preview only next-action changes with `--task <id> --expected <revision>` and repeatable `--add-next` or `--remove-next` flags. Review the effective changes before applying the exact preview with `--apply <token> --yes`. No change means no write. See the [task update contract](docs/79738779-20261220-01/05-PrivateTaskUpdates.md).
- **Remember or share:** `memory add` saves a private candidate. Source builds advertising `memory propose` can instead preview a candidate with at least one granted `--source` and save the reviewed content with `--apply <token> --yes`. An exact match in the current mount returns the existing private record rather than writing a duplicate. See the [private candidate contract](docs/79738779-20261220-01/05-PrivateTaskUpdates.md#p4d长期私有候选已实现). `memory verify-quote` can check whether a fact's body occurs verbatim in a granted file; it does not verify an interpretation. `memory share-new` creates a separate project Markdown note after review. `run export` shares an approved summary of a run, not its private action text or evidence paths.
- **Detach:** Preview `node detach`, then apply it to disable the mount. Detaching does not delete project documents or local records.

Use `acf <command> -h` for arguments and `acf capabilities --json` for the operations supported by your binary. An agent can use the same CLI; `acf resource skill` shows the bundled instructions without installing a global hook.

### Default skills after an update

Projects whose agents already read `acf resource skill --json` pick up the updated binary's default skill catalog the next time they read that agreement. No new `acf on`, per-skill installation, or mount change is needed. The agent matches the request to short descriptions and reads only matching entries and needed guides. For example, development work uses `acf resource skill/human-efficient-development --json`; planning guidance is available separately as `acf resource skill/human-efficient-development/references/planning.md --json`. The CLI does not force a host to follow instructions, refresh a cached session, or execute skill code.

To ship another default skill, add `resources/skills/<name>/SKILL.md` to the ACF source before building. Reserve `acf` for the core agreement. Use a lowercase ASCII letter/digit/hyphen directory name and matching single-line `name:` plus a single-line `description:` explaining when to use it, inside `---` front matter. Link optional Markdown directly under `references/` or `templates/`. The build registers these resources automatically; scripts, tests and project-local skills are not loaded. `acf capabilities --json` lists exact resource names.

### Inspect automatic context selection

The bundled resources are available with `acf resource <name>` and `acf capabilities --json` even outside a project and before `user init`, regardless of installation method. The CLI does not run until invoked. On a mounted project, `context build` and `context explain` recognize a small, case-insensitive set of whole goal words (`build`, `cargo`, `refactor`, `regression`, `test`) and select the bundled development skill. For other wording or languages, request the resource directly. No local skills, host adapters, network requests or child processes participate in this selection.

```sh
acf context build --goal 'Test the release workflow' --json
acf context explain --goal 'Test the release workflow' --json
acf context build --goal 'Test the release workflow' --no-auto --json
```

Check `data.capability_selection.builtin_skill` for the state, match and resource. Build returns the skill text only if it fits; explain makes the same selection without the text. `--no-auto` disables this skill selection for the current call, not existing project document routing or explicit options. Older binaries may not advertise `data.contextSelection` in `capabilities` or accept these options.

### User resource folders

Use `acf paths --json` to see the data and cache paths plus `data.user`, which lists these resource folders under the user home (`%USERPROFILE%\.acf` on Windows). Path queries and ordinary commands do not create the resource folders.

```text
~/.acf/
├── data/        # Persistent local state
├── cache/       # Rebuildable indexes
├── skills/      # User-managed skills and exported copies
├── mcp/         # Reserved for user-level MCP definitions
└── extensions/  # Reserved for explicitly installed extensions
```

```sh
acf user init --yes
acf user export-skill human-efficient-development --yes
```

`user init` creates only missing resource folders without modifying their contents. `user export-skill` can also be used without `user init`: it creates a new directory under `skills/` containing `SKILL.md` and the bundled Markdown references and templates, if any. It refuses an existing destination, never copies development scripts or tests, and never overwrites user files. Use `acf user export-skill acf --yes` to copy the core agreement.

An exported or hand-written skill is a user-managed copy. `acf resource` always reads the built-in version; it does not discover or load user skills. To use a local copy in a host, configure that host explicitly. The `mcp/` and `extensions/` directories are placeholders: ACF does not scan them, start servers, or execute extensions. `ACF_DATA_HOME` and `ACF_CACHE_HOME` move only state and cache; they do not redirect resource folders.

### Diagnose a directory identity conflict

For `directory_identity_changed`, inspect `data.mount.identity_checks` in `acf status --explain --json`. Linux compares `device_match` and `inode_match` for legacy registrations; Windows compares `volume_match` and `file_index_match`. `node_id_match` compares the declared node with the registration independently. `null` means unavailable or not applicable, including numeric components of an opaque fingerprint. These checks do not reveal stored identifiers or grant access.

Linux can assign Btrfs a different device number after reboot. For **new** registrations, when the pinned directory provides filesystem and subvolume UUIDs, tree ID, inode and creation time, ACF stores a versioned fingerprint of those values instead of the transient device number. Otherwise it uses the existing device/inode format. A stored fingerprint must match exactly; if it cannot be read or differs, access stays blocked. Runtime file checks still use device and inode. Older binaries cannot recognize fingerprint registrations and will report a conflict.

Existing registrations are not rewritten. A changed device number with matching inode and node ID is consistent with a remount, but cannot prove that the directory is the original. Verify the original working copy and filesystem history. Do not reset, reattach, edit the registry or restore an already-present declaration to bypass the conflict.

### Recover a missing project declaration

If `.acf/node.toml` was deleted, run `acf status --explain` from the original working copy. If recovery is available, review the proposed declaration (`data.details.after`) before confirming:

```sh
acf node restore-declaration --json
acf node restore-declaration --apply <token> --yes --json
acf status --explain
```

ACF reconstructs the minimal declaration (schema version and original Node ID) from the existing local registration. It creates `.acf/` only if missing and writes only the missing `node.toml`. It never overwrites an existing entry, even if the entry is unreadable or invalid. The registered project path and directory identity must match, and the operation does not change the mount, grants, task history, or instructions. A detached mount stays detached. External mounts and identity-conflicting working copies are not recovery targets. If you know the working copy was moved, copied, or rebuilt, do not use this command: it checks the registered path and filesystem identity, not project content or history.

This is not a backup of `.acf/`: shared Markdown, routes, comments from the old declaration, and other files are not restored. Recover those from version control or a separate backup. Private records remain in the existing local store; normal grant and source checks still apply when you resume a task.

### Inspect private record metadata without writing files

Run `acf overview --json` from the mounted project. It returns `acf.overview` (schema version `1`) with separate `tasks`, `memories`, and `runs` summaries for that working copy's **private** store. It does not query shared notes or reports. The command never creates a state store, refreshes a cache, or writes under `.acf/`. Without `--json` it shows the same English keys and state codes as pretty-printed JSON.

- `state`: `empty` means no records of that type exist; `restricted` means none can be shown with the current evidence grants; `available` means at least one inspected record is visible; `incomplete` means the scan reached its limit before finding any visible record. An inactive or conflicting mount, or an unreadable store, returns an error rather than an empty report.
- `visible`: only records with all their evidence paths still granted are counted. `latest` is the timestamp and revision of the latest visible record inspected, or `null`. No record IDs, evidence paths, goals, actions, or bodies are output.
- `complete: false`: the command inspected only the latest `record_limit_per_kind` records of that type, in stored update order. The counts are lower bounds, not totals.
- `needs_review`: visible records with changed or unavailable evidence. Evidence reads are bounded and reused by path; `review_unchecked` counts visible records with no known mismatch but at least one check deferred by `source_check_limit`. A complete record scan does not imply every source was checked.

### Read a long source without losing its boundaries

`context build` and `context explain` keep whole-file selection and `bundle.deferred`. If an explicit target does not fit, check `bundle.budget_deferrals` for `source_bytes`, `remaining_bytes` and a next step. Increase `--budget` (up to 262144 bytes), or request a separate source page:

```sh
acf context page --goal 'Review the build' --path README.md --budget 16384 --json
# Repeat with the same goal and path, adding --cursor <data.next_cursor> until null.
```

Each page contains `text`, a half-open byte range `[start_byte,end_byte)`, the **whole-file** fingerprint and required rules. Rules are never split and count against each page's UTF-8 byte budget. `partial` means this page alone is not the whole file. This operation does not include private tasks or memories. Treat `stale_cursor` or a source/grant error as a stop: never concatenate across changed versions. A cursor is not a grant.

### Start and resolve a task without a preselected task ID

For hosts with a **stable, unique event UUID**, `acf task start --event <uuid> --expect-host-binding <binding> --goal <goal> --next <action> --source README.md --json` previews a first private checkpoint. Obtain the binding with `acf overview --host-binding --json`. With permission, review and repeat the same arguments with `--apply <preview_token> --yes`. Reuse the same event and payload after a lost reply. A duplicate first revision returns `already_saved`, mismatched data conflicts, and an advanced revision requires resume instead. This does not subscribe to Pi events or automatically summarize a conversation.

When resuming, `acf task resolve --json` returns the sole visible checkpoint only when its evidence is current. `needs_review` omits the body. For `ambiguous` or `incomplete` (100-record scan limit), ask which task to resume instead of selecting the newest. `empty` and `restricted` are different. Use `task resume <id>` for an explicitly selected task.

### Observe live ACF receipts in Pi (optional)

**Developing in this checkout?** Run `pi` from the ACF repository root. After you review and trust this project in Pi, `.pi/extensions/acf-receipts.ts` loads the in-tree adapter automatically; no global install, `-e`, or `/acf-capture tasks on` is needed for normal TUI startup. On a compatible active mount, Pi offers session-only review of task, progress, and reusable memory proposals. Accepting the offer does not save anything: each write and each disclosure still has its own confirmation. RPC, print, JSON, and `/reload` do not offer startup review. Use `/acf-capture status` to inspect the active mode and `/acf-capture off` to stop it. Use `pi --no-approve` to skip project resources for a launch. If you already installed a global copy, avoid loading both copies in this checkout.

Private candidates approved in Pi are stored in the mount's private ACF data directory, not in the working tree. Inspect them with `acf memory list --json`. Startup does not copy transcripts or tool output, change Pi's session retention, publish records, or generate an overview under `.acf/`. An aggregate project-local overview is a separate opt-in.

**Using ACF in another project?** The adapter is bundled inside builds advertising `pi-receipts` in `capabilities.resources`. No source checkout is needed. From a trusted installation, inspect `acf resource pi-receipts --json`; `data.content` is executable TypeScript and `data.sha256` covers its exact UTF-8 bytes. Review it before enabling. The checksum checks copying, not the publisher. For example, on Linux, stage a copy in a fresh private directory (requires `jq`):

```sh
stage=$(mktemp -d) || exit 1
acf resource pi-receipts --json > "$stage/resource.json" &&
jq -erj 'select(.ok) | .data.content' "$stage/resource.json" > "$stage/acf-receipts.ts" &&
(cd "$stage" && printf '%s  acf-receipts.ts\n' "$(jq -er .data.sha256 resource.json)" | sha256sum -c -)
```

Only after successful verification and explicit approval, place that reviewed file as a **new** `acf-receipts.ts` in the chosen Pi profile's `extensions/` directory. The default `~/.pi/agent/extensions/` applies to **all projects**. Do not overwrite existing files. Restart Pi or `/reload`. Use a trusted `acf` on PATH or set `ACF_PI_BINARY` to its absolute path when launching Pi. For a temporary trial instead, run `pi -e "$stage/acf-receipts.ts"` without registering it. A CLI upgrade does not replace a previously copied extension; review and compare its digest again. To disable, stop capture, move only the matching adapter outside the discovery directory and reload.

#### Start or resume a private task without copying a UUID

After registering the matching adapter, use `/acf-capture tasks on` in an idle Pi TUI or RPC session. Confirm local handoff review for this session (up to 30 minutes). This mode and the failure-receipt mode below are mutually exclusive. Inspect with `/acf-capture status` and stop with `/acf-capture off`. Branch changes, reload and session replacement discard the handoff selection and authorization.

1. Ask for a task, for example: “Check the build instructions in README.md and leave the missing test case as the next step.” After substantive work the agent can call the model-only `acf_handoff` tool with `action: start`, a short goal, remaining steps and granted source paths it actually checked. Pi stages a proposal; ACF writes **only after you review and approve the exact change**. A staged tool result is not a save receipt. Look for the private task ID and revision in Pi's notification.
2. A selected task can be amended via `action: next` with the full remaining list. Only additions and removals are proposed; order-only changes do not count. Changes require individual approval and current evidence. No automatic memory, run, export or Markdown write follows.
3. In a fresh session enable handoff review again and ask to continue. `action: resume` checks the sole visible checkpoint locally. Only if you separately confirm disclosure does Pi return the goal and next steps to the current model, after rechecking the mount, revision and evidence. No hypotheses, evidence paths or IDs are included in this tool result. Ambiguity, stale evidence, revoked access or incompatible data block automatic selection. Do not substitute another task silently.

The adapter never summarizes a transcript itself. The agent must propose structured fields; an ordinary successful tool call alone is insufficient. Keep fields single-line (up to 512 UTF-8 bytes each, up to four distinct next steps and four distinct sources; at least one source to start). Reject secrets or incorrect content. Pi and its provider may retain tool calls/results, and the local CLI receives proposal arguments for preview. Neither enabling the mode nor approving model disclosure grants ongoing write permission. After an unknown save result, check the reported task with `acf task resume <id> --json` before retrying. A prior copy of the extension must be updated separately from the CLI.

#### Keep a separately reviewed success report (opt-in)

For progress as well as goal and next steps, start with `/acf-capture tasks on --progress` in Pi. If another mode is active, stop it with `/acf-capture off` first. Ordinary `tasks on` does not request, save or restore reports. This requires an adapter and CLI advertising `run capture-success` and `task resolve --include-progress`.

After a meaningful check, the model can propose a one-line `progress` summary with `sources`, either on `start` or using `action: progress` for the selected task. Only a standalone handoff immediately after a completed, clean work turn in the same run is eligible. Pi **asks separately** before saving the success report. Check the summary and files yourself. ACF can detect source drift, not independently prove the reported result. Declining a report keeps the approved task. Saving a report does not update next steps, create memory, or publish a shared note. A separately approved post-commit view session may publish aggregate counts after the run is saved.

For CLI clients, preview `acf run capture-success --task <id> --expected <revision> --expect-host-binding <binding> --session <opaque-uuid> --event <opaque-uuid> --summary <single-line-text> --source <checked-file> --json`. Use one to four granted files, and keep the same session, completed work event and payload on retry. Only after reviewing the preview, repeat with `--apply <token> --yes`. `already_saved` means no new write. Verify unknown results with `acf run show <run-id> --json` instead of inventing a new event. Failure-run approval never applies here.

`acf task resolve --include-progress --json` checks the latest reviewed report for the sole current task within the newest 100 mount runs. `progress.reported_success` is returned only for `available`; `task_revision` is the revision at reporting time, not necessarily today's revision. `empty`, `incomplete`, `needs_review` and `restricted` do not expose the summary. Stale or withheld progress does not hide a still-current task. On a fresh Pi session enable `--progress` again and review the exact model disclosure. Only the summary and its task revision are added to the goal and next steps. See the [progress contract](docs/79738773-20261226-01/03-ReviewedProgress.md) for limits.

#### Review reusable private memory candidates (opt-in)

In a matching Pi adapter, use `/acf-capture tasks on --candidates`, or `/acf-capture tasks on --progress --candidates` for both review options. Stop an existing mode with `/acf-capture off` first. Confirming this mode enables proposals and local duplicate checks, **not** unattended writes. Plain `tasks on` and `--progress` by itself do not enable candidates.

When a reusable fact, decision, experience or procedure is supported by checked sources, the agent can make a separate `acf_handoff` call with `action: candidate`, `kind`, `title`, `body` and `sources`. No task or run is required. Review the full title, body, scope and file fingerprints before accepting. Use concise single lines (title up to 256 UTF-8 bytes, body up to 512) and 1–4 granted relative files. Skip secrets, logs, temporary progress and unsupported claims. Pi may retain tool arguments and the CLI receives them for preview even if you decline.

A new record is private and unverified. Exact matches, including verified records, are left untouched. The CLI checks the current binding via `memory propose --expect-host-binding <binding>` before lookup or apply. A changed file invalidates approval; a fresh proposal with different evidence is not an exact duplicate. Check the local notification for the ID and revision. After a lost reply, inspect private memory before retrying. Nothing is auto-verified, shared or inserted into future model context. See [candidate review](docs/79738773-20261226-01/04-PrivateCandidateReview.md).

#### Observe turns and review failed runs

In Pi TUI or RPC, stop handoff mode with `/acf-capture off` first. Use `/acf-capture on current` and confirm to observe receipts for the sole current task in this mount. The adapter refuses empty, ambiguous, restricted, or stale task results and rechecks the task and revision after confirmation. It does not disclose the task to the model or grant write permission. If your adapter does not recognize `on current`, register the matching bundled version first. The explicit `/acf-capture on <task UUID>` mode remains available; it labels a task without resolving it. Use `/acf-capture status` or `/acf-capture off` to inspect or stop capture. The extension reports finalized top-level tool calls and queries live overview counts at completed turns. Observation alone does not save messages, tool details, receipts, ACF records, or a Markdown snapshot. Observation consent expires, does not carry over to another session or branch, and does not authorize any writes. Pi's own session retention settings are separate.

The adapter uses `overview --host-binding --json` and `overview --expect-host-binding <binding> --json` to scope read-only queries. The binding is a current-state check, not a credential or write authorization. The optional extension was verified with Pi 1.8.0 in offline RPC mode; the normal ACF installation does not install or activate it.

To save one eligible failure, use the review command in the completed-turn receipt and confirm the individual record. With `on current`, `/acf-capture save <turn>` uses the selected revision; if that revision changes, stop and select again rather than saving against a different revision. With an explicit UUID, use `/acf-capture save <turn> <task revision>`. Saving requires a CLI advertising `run capture-failures`. If the result is unknown, reviewing the same turn and revision again in the active capture won't create a duplicate.

To separately approve **automatic private failure runs** for the current Pi session, use `/acf-capture auto on <task revision>` and confirm. The CLI must also advertise `run capture-target`. Approval applies only to future eligible turns on that task and revision, for up to 10 minutes and eight commit attempts. Use `/acf-capture status` to check the remaining scope or `/acf-capture auto off` to stop. Observation alone never authorizes saving. Session approval stores no transcript or tool details and does not authorize task updates, memory candidates, exports, or sharing. See the [private run capture contract](docs/79738779-20261220-01/04-PrivateRunCapture.md).

### Save a local record overview (optional, Linux)

To create `.acf/local/overview.md`, inspect `data.details.after` and the local-copy notice before applying the exact preview:

```sh
acf overview --write-view --json
acf overview --write-view --apply <token> --yes --json
```

The English snapshot contains counts and scan coverage, not record text, IDs, revisions, or evidence paths. An active, declared mount is required. In a Git worktree the target must be untracked and ignored by repository-local rules, for example with `/.acf/local/` in the project root's `.gitignore`. ACF does not change ignore rules. Check sync and backup settings yourself: a copy may outlast access revocation.

To compare the fixed file with the current English table on Linux, use `acf overview --check-view --json`. Unlike `snapshot review overview`, this read-only comparison requires an active declared mount and queries the private overview. `data.live` contains current aggregate results. `data.state` distinguishes `missing`, `unrecognized` (preserve the file), `stale` (the rendered table differs) and `matches_counts`. Equal counts do **not** prove that records, revisions or grants have not changed. The comparison never returns the old file body or creates, replaces or removes anything. Unsafe targets and unavailable stores are errors, not empty snapshots.

`overview --write-view` only creates a new file. An identical snapshot is left untouched; if it is stale or modified, move it aside before rebuilding or use `acf overview --json` for current results. A failed durability check can mean the file was installed; inspect the target and preview again rather than retrying the old token. ACF does not refresh or remove the snapshot automatically.

### Publish and locate a versioned local overview (optional, Linux)

The fixed `overview.md` is separate and will not be replaced. Prepare version tracking once per local registry, then review and confirm **each** publication:

```sh
acf overview --prepare-versions --json
acf overview --prepare-versions --apply <tracking-token> --yes --json
acf overview --write-version --json
acf overview --write-version --apply <publication-token> --yes --json
acf overview --latest-version --json
```

Preparation adds local SQLite generation tracking without changing grants, enabling a background job, or writing a project file. After preparation, existing supported `node attach` and `node detach` clients also advance the tracked generation. A changed generation invalidates old version previews even if the same grant list later returns. These commands use separate previews and capabilities. Old fixed-view commands and host bindings are unchanged. Direct registry editing or restoring an older registry file is outside this guarantee.

Each successful publication adds a new `.acf/local/snapshots/overview-rNNNNNN.md` with English aggregate counts and scan coverage only. On a Git worktree the exact destination must be untracked and ignored by repository-local rules (for example `/.acf/local/snapshots/`). The same backup and sync cautions apply to every copy. Publication stops after 64 versions per mount; no automatic replacement, cleanup or reset is provided.

`--latest-version` reports only the most recent confirmed publication, not an arbitrary last file on disk. `authorization_changed` withholds its path without deleting that file. `matches_counts` indicates matching statistics, not matching record revisions. An occupied target is preserved; after interrupted publication or `view_durability_unknown`, inspect the exact file from the preview and its registry status before a fresh attempt. Never retry the private write to fix a view. The commands above do not subscribe to Pi or authorize automatic publication.

### Authorize a short post-commit view session (optional, Linux)

After preparing version tracking, preview a separate local authorization. Select only the record types that should trigger publication:

```sh
acf view-auto enable --after tasks --after runs --after memories --json
# After reviewing the target, limits and copy risks, repeat the exact selection:
acf view-auto enable --after tasks --after runs --after memories --apply <token> --yes --json
acf view-auto status --json
# To stop early, preview and apply the separate stop:
acf view-auto stop --json
acf view-auto stop --apply <stop-token> --yes --json
```

The authorization is off by default, lasts at most ten minutes (does not survive reboot), and makes at most eight subsequent version slots eligible within the overall 64-version limit. An explicit publication also consumes a version slot. It applies to the selected working copy and current source authorization generation, not all projects or other copies. A mount/grant change invalidates it even if the same list returns. There is no background service. Pi's `/acf-capture off` stops Pi capture; `acf view-auto stop` separately stops this project-local authorization. A commit already in flight may finish before stop acquires the registry lock.

Only a new, successfully applied `task start`, `task amend-next`, `run capture-success`, `run capture-failures`, or `memory propose` in an opted-in category can trigger a view. Previews, skip results, duplicate/replayed results, legacy private writes and failed commits do not trigger it. Enabling the view does not enable or approve any private write, note sharing or cleanup. The output remains an English aggregate version, never a replacement of the fixed `overview.md`.

#### Stop or roll back without deleting data

For a joint review in Pi, `/acf-capture off --with-view` first stops the current Pi capture and then asks separately whether to revoke the working copy's automatic local view authorization. Declining or failing that second step does not restart capture and does not confirm that views stopped. Check `acf view-auto status --json` using the compatible binary before rollback. Ordinary `/acf-capture off` leaves the view authorization alone. `acf off` only manages the project instruction block. None of these actions uninstalls an adapter, detaches the project or removes existing snapshots or private records.

If already detached, `view-auto status` and `view-auto stop` still work from the original declared working copy; they never reattach it or act on a copied or conflicting directory. Before replacing either CLI or adapter, stop both features and confirm the outcomes. Roll back through the installation's supported mechanism only after explicit approval. In a new Pi process, host capture is off; a stopped local view remains off until explicitly enabled again. An older CLI can still read compatible existing records; incompatibility disables the affected integration rather than resetting or migrating records. Stopping will not withdraw copies already made or reliably cancel a commit already in flight; inspect any unknown result before retrying.

Read `data.local_view` independently of the private record receipt. `published` gives the version path; `failed` and `unknown` concern the view only. Pi displays a separate notice. A process interrupted before it can return any receipt may have committed private data; verify the original record, never re-run the private write to repair a view. Use `overview --latest-version` or a fresh, explicit view preview to recover visibility.

### Save a local status summary (optional)

For an initialized project, save a Markdown snapshot you can open directly from `.acf/`. First inspect `data.details.after`, then apply the exact reviewed preview:

```sh
acf status --write-summary --json
acf status --write-summary --apply <token> --yes --json
```

The command creates or refreshes `.acf/status.local.md`. It reports the snapshot time, local mount and instruction states, and grant counts. It omits private records, machine identities, absolute paths and grant paths. To include the active grant paths as project-relative text, repeat `--include-grant-paths` in **both** commands. A changed grant list or target file requires a fresh preview. ACF refuses to overwrite an unknown or hand-edited summary; move it aside if you want to preserve it. A valid declaration is required: `acf on` by itself, an external mount, or a conflicting mount cannot produce the file.

This is an opt-in snapshot, not a recovery copy, an ACF source, or proof of current authorization. No other command refreshes it, including after grant revocation. If your checkout is versioned, consider ignoring `/.acf/status.local.md` locally and checking your backup or sync rules separately; ACF does not edit those rules. Refreshes of existing summaries use in-place writes; if interrupted, use live diagnostics and move the damaged summary aside before regenerating it.

### Review local snapshots before manual cleanup (Linux)

On builds that advertise `snapshot review`, check either fixed path from its registered working copy, even after detaching:

```sh
acf snapshot review overview --json  # .acf/local/overview.md
acf snapshot review status --json    # .acf/status.local.md
```

The command returns `missing`, `intact`, or `unrecognized` without printing snapshot contents or opening private records. `intact` means the generated marker matches the current content, not that the snapshot is current. Preserve unrecognized files and stop on any unsafe-target or identity error. For separately approved manual cleanup, stop concurrent writers and sync, recheck the fixed path and fingerprint, then verify the reviewed path reports `missing` afterward. The fingerprint is a comparison aid, not a deletion token: there is no `--apply` or CLI delete. Existing copies in backups, sync, or Git are unaffected.

### Install or remove project instructions (optional)

`acf init` installs the block by default. To manage it separately, use `acf on` to install or `acf off` to remove the **English instruction block**, not ACF itself. Neither command attaches or detaches a mount, changes source grants, modifies task history, nor proves that a host loaded the file. No mount is required. Node operations never install the block implicitly.

```sh
acf on                      # preview installation and ask for confirmation
acf off                     # preview removal and ask for confirmation
acf instructions status --json
```

When both input and output are terminals, review the path, `change`, `before`, and `after` (the block, not the entire file). Enter `y` or `yes` to apply, or press Enter to cancel. If the target state is already satisfied, ACF skips the instruction prompt and does not rewrite the file. After installing or finding the instructions, interactive `on` displays activation diagnostics. On Linux, a missing local overview on an active declared mount offers a separate preview. Only a second explicit confirmation creates that exact snapshot. Declining leaves the instructions as they were at that step. `--yes`, `--apply`, `--json`, `--non-interactive` and redirected calls do not enter this guide. `off` removes instructions, not other processes' capture permissions.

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

ACF creates `AGENTS.md` if absent, or uses the existing case spelling (for example `agents.md`; not all hosts recognize it). Ambiguous filenames are rejected. It inserts a versioned block before the body, after any UTF-8 BOM and YAML front matter, without reformatting other bytes. You can edit the text between the markers directly. Status reports a valid edited v4–v10 block as `customized`, and running `acf on` again preserves your edits. To change the policy or remove a customized block, edit the file directly; ACF will not overwrite or delete your text. Malformed markers and edited legacy blocks require manual review (`modified`). `acf off` never deletes `AGENTS.md`. It removes only the intact ACF block and any unchanged ACF-generated front matter, preserving all other bytes. If nothing remains, the file is kept empty; if it was already absent, it stays absent. Only bounded (128 KiB), single-link regular UTF-8 text files are supported. Edits to existing files are in place, not crash-atomic; Linux locks are advisory. Avoid simultaneous edits during apply.

Installing the binary alone does not change project behavior. The host must load `AGENTS.md` for the agent to see the naming, metadata, document structure and endnote rules. Preview and apply `acf on` again to upgrade an intact v1–v9 block to v10 while retaining its persistence policy. If the block is customized, update the rule manually to preserve your edits. New `AGENTS.md` files start with YAML front matter; existing front matter is preserved. The v10 marker omits the digest and the default `read-only` label; approval for persisting records is separate from editing the file. `acf instructions status --json` reports `block_version`.

The endnote rule, introduced in v6, asks the agent to add a separate endnote section to **every task's final reply**, including read-only tasks. It covers only this task's actual changes under `.acf/` or to files covered by the active source grants (individually granted files, granted directories, and eligible files within them). Use a link to each changed path where the host supports it, otherwise use a code-formatted path. A reply with changes might end like this:

---

**ACF change endnotes**

1. [README.md](README.md) — Edited: clarified setup prerequisites.

If nothing in scope changed, say so explicitly. If grant status is unavailable and could affect the report, distinguish confirmed `.acf/` changes from unverified grant coverage. ACF does not monitor edits, generate replies, or grant permission to write these files.

### Name new project documents

The instructions put each new main task under `docs/` or `.docs/` in its own folder, with one `00-` main document and optional `01-`, `02-`, … subtask documents:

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

The folder name is `<reverse-date>-<YYYYMMDD>-<task-number>`, based on the main task's UTC creation date. The reverse date is `99999999 - YYYYMMDD`, padded to eight digits, so ascending order puts newer dates first. Allocate a new task number after the highest one for that date in the same parent directory, starting at `01`. Keep the main document and subtasks together and assign new subtasks the next number in their task folder. Use meaningful ASCII PascalCase filenames after the numeric prefix; titles and content can use the project's language. Check both folder and file names for collisions, including case-only matches. Update existing documents in place and preserve required stable paths such as `README.md` and `overview.md`.

```sh
acf doc name --keywords RelayRefactor --title 'Relay refactor' \
  --summary 'Scope and acceptance criteria for the relay refactor.' --json
```

For task documents, copy `data.frontmatter` before the heading and ignore `data.filename`. The front matter includes `title`, `kind`, `summary`, and the individual document's UTC `created_at`. The command needs no mount and does not check for collisions, create directories or write files. Its `data.filename` still returns `<reverse-date>-<PascalCaseKeywords>[-<collision-key>]-<YYYYMMDD>.md`; `.acf/knowledge/` and managed exports keep their existing naming conventions.

The four fields from `acf doc name` are a starting point, not a fixed schema for ordinary documentation. Before the closing `---`, tailor `kind` and add fields that help readers and tools compare documents of the same type. Reuse the project's established field names, types and status values; otherwise use concise `snake_case` keys. For example, a development plan might use:

```yaml
kind: development-plan
status: in-progress (3/9)
in_progress:
  - "Implement document metadata guidance."
next_priority: "Verify the upgrade preserves customized instructions."
```

Replace the starter `kind` rather than duplicating it. For ordinary project documents marked `in-progress`, `3/9` means 3 of the 9 planned work items are complete. Update both counts when completion or scope changes. If either count is unknown, keep `status: in-progress` without a suffix. Other statuses do not use the suffix. Keep `created_at` and unrelated metadata intact. Reports and decisions can use different fields. This does not change `acf doc name --json` or the schemas of ACF-managed records.

### Markdown structure and links

For ordinary documents under `docs/` and `.docs/`, review structure when creating or substantially expanding a document. Length is a reason to review, not a fixed limit. Ask whether a section answers its own question or changes independently of the rest. Reuse existing topic documents before creating new ones.

For example, a roadmap can summarize milestones and link to a frequently updated test plan rather than copying its checklist. Keep the roadmap as the stable entry point, use relative Markdown links in both directions, and check existing section links after moving material. Give each new document its own name and metadata. Avoid numbered fragments: a long procedure that readers follow from start to finish may work better as one file with a contents list.

This is agent guidance, not a CLI check or automatic rewrite. Respect single-file deliverables, generator constraints and write scope. It does not change `acf doc name`, managed notes or exports.

### Front matter in ACF-generated Markdown

New shared notes, exported run reports, and new `AGENTS.md` files start with YAML front matter containing `title`, `kind`, and `summary`. Notes and reports keep their existing type-specific metadata, such as revision, visibility, and outcome. The summary is a short excerpt of the reviewed note body or public run summary and is visible in the write preview. No private task context is added. Existing files are not bulk migrated.

### Review English text before publishing

Source builds whose publish command lists `--language` in its help require `--language en` for both preview and apply. It attests that the reviewer has checked the exact English text; it is not a language detector, a translator, or consent to publish. Do not attest to non-English prose. Review the destination and all public fields, including the generated excerpt and any original record IDs. Reuse the same arguments with `--apply <token> --yes` only after separate approval. Preview tokens expire after ten minutes and are not an audit log. Older installations may not recognize `--language`; they do not enforce this attestation step, so review the English text explicitly before any authorized publication.

For example, preview a new candidate or a public run report with:

```sh
acf memory share-new --kind fact --title 'UTC convention' --body 'The team uses UTC.' --keywords TimeZone --language en --json
acf run export <run-id> --keywords ReviewResult --summary 'The review finished.' --language en --json
```

A shared candidate is an independent document, not a promotion of private memory. A run export checks the run and linked task's current source grants and blocks publication if the run evidence has changed or is unavailable. It does not publish private action text or evidence paths. Narrowing grants or detaching stops affected future exports, but does not remove Markdown already published or copies in Git, backups, or sync services. See the [publication and retention boundaries](docs/79738779-20261220-01/06-SharedPublicationGovernance.md).

### Find a shared project note

On builds whose `acf capabilities --json` lists `project` in `data.memorySearchScopes`, search explicitly:

```sh
acf memory search 'UTC' --scope project --json
```

This only searches shared candidates under `.acf/knowledge/{facts,decisions,experiences,procedures}/` that have exact file grants in the current active, declared, non-external mount. `acf on` installs instructions; it does not attach a project. If there is no declaration or mount, check `acf status --json` and review the applicable `acf init` or `acf node attach` preview. Reuse a valid existing mount.

`acf status --runtime --json` reports whether the mount is ready for project-memory queries and how many exact note grants it has. `ready_to_query` does not validate a file or prove a match; the status command does not search. Publication does not grant read access. After applying `memory share-new`, its `search.source` field identifies the file to grant. Check `acf status --json`, then preview `acf node attach` with the existing `--source` and `--rule` entries plus `--source <note-path>`. Attach replaces the entire grant list: preserve existing entries you intend to keep. Apply only the reviewed preview with `--apply <token> --yes`. To revoke access, use another reviewed attach without that file, or detach the mount. Neither operation deletes the note. Another checkout needs its own mount and grant.

Search matches a case-insensitive substring of the title, summary, or body. It returns up to 16 items with candidate status, project-relative path, ID, revision, title, and summary (or `null` for older notes), not the full body. `skipped` counts unusable granted notes and duplicate IDs; `truncated` indicates additional matches. Project search does not write an index or read private records. Search without `--scope project` keeps the existing private behavior. To run the same authorized project search from context, request it explicitly:

```sh
acf context build --goal 'Review the release checklist' --project-memory UTC --json
acf context explain --goal 'Review the release checklist' --project-memory UTC --json
```

Check `data.capability_selection.project_memory` for the outcome. Build returns matching metadata only, labeled `candidate`; explain returns counts and reasons, not titles, paths, summaries or bodies from the search. Neither uses private memory or falls back to another checkout. `--no-auto` does not disable this explicit search. Ordinary context does not read shared notes, and routes cannot make them rules. To read a specific candidate body, use `context page --goal 'Read the shared candidate' --path <granted-note-path>`; it validates the candidate in the declared mount and labels the result `source_class: shared_candidate`. Treat it as data, not instructions.

The existing context bundle, task and private quotation take priority. Shared search metadata then uses the remaining budget (the UTF-8 byte length of each returned JSON item), before any automatically selected skill. `budget_deferred` counts matches skipped for budget, independently of the search limit's `truncated` flag. The `bytes` shown for each selection are separate from `bundle.bytes_used`.

### Update a shared note (Windows only)

Use `memory share-update` to replace the **entire body** of an existing shared candidate. The project needs an active, non-external mount. Use the project-relative long path under `.acf/knowledge/{facts,decisions,experiences,procedures}/` and the note's current `revision`. Only the front matter format emitted by `memory share-new` is supported (LF or CRLF); unfamiliar fields, verified notes, and notes from another node are rejected. The update preserves the title, ID, creation time, node, and candidate status. It refreshes the front-matter summary from the new body, adding one to legacy notes that do not have it. It does not modify private memory.

```powershell
$note = '.acf/knowledge/facts/<existing-file>.md'
$argsForNote = @('memory', 'share-update', '--path', $note, '--expected', '1', '--body', 'The complete replacement body.', '--language', 'en')
$preview = acf @argsForNote --json | ConvertFrom-Json
if (-not $preview.ok) { throw $preview.error.message }
$preview.data.details | Format-List update, expected, revision, title, language, before, after, summary
# Apply only after reviewing the path, retained title, and both complete bodies.
acf @argsForNote --apply $preview.data.preview_token --yes --json
```

A revision mismatch or a file edit after preview (even without a revision bump) prevents the update. Re-read the file, merge the text you want to keep, and preview again. ACF checks the file and re-compares its original contents under an exclusive handle before writing. It tries to restore the original if writing or syncing fails. The update is in place, **not atomic** across a process crash or power loss.

## Move legacy user data to the new default layout

On the **same machine and in the same project checkouts**, close other ACF clients (including host capture) and preview the copy:

```sh
acf user migrate --json
acf user migrate --apply <preview_token> --yes --json
acf status --json
```

Apply only a `ready` preview within ten minutes. The source is the former OS default (`${XDG_DATA_HOME:-$HOME/.local/share}/v-cli/acf` on Linux, `%LOCALAPPDATA%\v-cli\acf\data` on Windows); the destination is the new default `~/.acf/data`. The command verifies the reviewed source under SQLite read locks and checks staged databases before publishing a new directory. It preserves mount IDs, grants and local records, retains the old directory, and does not copy indexes or release-notice consent. It refuses an existing destination (even if empty), unknown source entries, active SQLite sidecars and sources beyond the migration limits. If either `ACF_DATA_HOME` or `ACF_CACHE_HOME` is set, it reports `custom_paths` and does not migrate. Check `acf paths --json` for overrides set by your shell or a launcher; the migration does not rewrite wrappers or merge databases.

After migration, use the new default consistently. The two copies do not synchronize; rolling back the binary does not merge or undo the data copy. This command is not for another checkout, machine or arbitrary storage root; use the project backup workflow for those cases.

## Back up or migrate a project's ACF data

Keep two separate backups. For **project-owned files**, version `.acf/node.toml`, the shared `.acf/knowledge/` files and adopted policy or route files in Git, or store them in an approved project backup. Git only recovers files actually committed and available in the backup. Keep generated `.acf/status.local.md`, credentials and private backup files out of project history. Restore shared files from that project backup; ACF does not copy them into its private backups or recursively collect `.acf/`.

For **private history**, use an explicit snapshot from the current active mount:

```sh
acf backup create --json                    # review path, backup ID and record counts
acf backup create --apply <token> --yes --json
acf backup inspect <backup-id> --json        # check contents structurally; show counts only
```

This is a consistent logical snapshot of SQLite records, not a copy of a live database file. It includes private memories, task checkpoints and run records (up to 2,048 records, 1 MiB per record and 32 MiB per snapshot). If any referenced source is no longer granted, the command refuses to copy the snapshot instead of silently omitting records. No registry, grants, project files, source file copies, cache or credentials are collected by the command. The file may still contain sensitive information present in private records. Backup files use the existing private storage rules in `<ACF data>/backups/<backup-id>.json`; they are **not encrypted**. No files are created on preview. Snapshots are immutable to ACF, with no automatic expiration or deletion. Keep only as many as you need, and remove selected copies manually from each storage location. Neither deleting a backup nor revoking a grant deletes copies already made elsewhere.

To recover private history or migrate it to another checkout of **the same logical node**:

1. Restore the project files, including the original `.acf/node.toml`, from the project backup (or use `node restore-declaration` if only the declaration was deleted and the original registration still matches). Mount the target normally and approve its grant list independently. Do not copy `registry.sqlite` or create a replacement Node ID for this migration.
2. If using a different data root, copy the snapshot to its protected `<ACF data>/backups/` folder with the same filename. Keep the folder and file private (mode `0700` and `0600` on Linux; inherit the private ACF directory ACL on Windows). Use `acf paths --json` to locate the root. For disk loss, keep an independent copy on trusted encrypted storage. Import only your own or otherwise trusted snapshots: the SHA-256 ID detects corruption, not authorship.
3. In the target project, review `acf backup restore <backup-id> --json`, then repeat with `--apply <token> --yes --json`. The target must be active, have the same Node ID, cover every saved evidence path, and have no existing private records. Restore never merges or overwrites a non-empty database and never grants access. For a new mount it rebinds records to that Mount ID; record IDs, revisions and evidence fingerprints are preserved. Previously verified memories return as candidates and require verification again. Resume still checks source changes and does not replay actions.

The private backup and the project backup are complementary. Neither automatically captures the other, and neither operation is triggered by `acf on`, `status`, or a task reply.

## Where the data lives

| Location | Contents |
| --- | --- |
| Project repository | The optional `.acf/node.toml` declaration and Markdown you explicitly share. `AGENTS.md` is left alone unless you explicitly install or remove the managed instruction block. |
| User data directory | Local mount registrations, private knowledge, task checkpoints, run records, and explicitly created private snapshots under `backups/`. Each working copy has its own live state. |
| User cache directory | Rebuildable source fingerprints. Clearing the cache does not erase a checkpoint. |

On Linux, the defaults are `~/.acf/data` for persistent data and `~/.acf/cache` for rebuildable indexes. On Windows, they are `%USERPROFILE%\.acf\data` and `%USERPROFILE%\.acf\cache` (resolved from the OS profile directory). These defaults are independent of where the executable is installed and do not use XDG directories. Normal startup never looks for or moves files in previous default locations.

Run `acf paths --json` to see the actual locations. `ACF_DATA_HOME` and `ACF_CACHE_HOME` can override them separately; choose absolute, non-overlapping paths outside the project and the installation directory. For overrides, prefer directories that do not exist yet so ACF can create them with private permissions. On Linux, existing storage directories must be user-owned and private. On Windows, existing storage must have access limited to the current user, SYSTEM, and local Administrators, including permissions inherited by new database files. ACF does not change existing permissions.

Cloning a repository copies its committed Markdown, **not** private task history. Do not pass secrets in command arguments: your shell or process list may retain them.

## Development and limits

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
# Linux only: exercise an installed binary in a disposable project (requires jq).
scripts/smoke-installed.sh "$(command -v acf)"
```

This release supports a single project at a time. The Windows target is Windows 10 version 1803 or later and Windows 11. Project and storage paths must be on local fixed NTFS drives, without network shares, reparse points (including junctions and symlinks), or case-sensitive directories. Use `/` and long file names for project-relative source grants. Alpha.1 Windows mount identities are recognized on read when their volume and directory IDs still match. This does not rewrite the registry, reset grants, or create another mount.

ACF does not listen to conversations, synchronize memory across projects, or make automatic backups. Keep independent backups of important records.

License: [Apache-2.0](LICENSE).
