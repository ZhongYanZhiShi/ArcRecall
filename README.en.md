English | [简体中文](./README.md)

# ArcRecall

**Batch integrity checks** are available for selected scan results and queue items (up to 200 per batch). Checks run sequentially and continue after failures. Cancel while retaining completed results, retry only failed entries with a corrected password, or select only passing entries before confirming import. Retries retain other entries and their original check times. Split volumes are grouped. Passwords are session-only and cleared from the input after completion; no dictionary search is performed. Results describe files at the time of checking, without separately checking nested archives. Export JSON/CSV reports with optional file paths (off by default). Starting another batch replaces the backend's current results; export before replacing them or exiting.

**Queue management** adds up/down ordering for waiting items, bulk removal, and applying a validated preset to selected waiting items. Presets preserve session passwords and recalculate output locations. **Pause after current item** allows the active archive to finish before stopping scheduling; resume when ready or cancel the pause request. **Stop batch** requests cancellation. If the native task has yet to start, the item stays queued. During the saving stage, the current result is finalized and remaining items stay queued. Editing is available while idle or paused. Optional queue memory preserves ordering and processing options, but never passwords or engine progress; restarting still requires manual execution.

If saving queue memory fails before launch, both queues pause with the item waiting. Retry the save and continue manually. Resuming compression checks the existing task ID first if the job already started. A successful extraction keeps its output and the batch continues even if the history, dictionary counts, queue status or task record could only be partially saved. The result displays a warning.

An interruption during verification after archive creation appears as **Partial** in task records, filters and restored backups. Existing records are interpreted on read and left intact. You can verify the output separately.

**Processing presets** save output location, dictionary group, recursive extraction, compute mode and whether to open the output when done, without passwords. Save up to 100 presets; replacing an existing name requires confirmation. Applying a preset checks that its output directory and dictionary group still exist. Presets affect current options and subsequent imports, preserving dedicated options on queued tasks. They are stored in `processing-presets.db` and included in unified backups.

**Scan folder** detects archives by content, optionally searches subfolders, and groups split volumes into one entry. It skips links and junctions, reports inaccessible or invalid candidates, and neither extracts nor tests archive integrity. Filter and select results before confirming import; new items capture current processing options and never start automatically or reset existing queued items. Scanning stops at 20,000 filesystem entries, 1,000 archives or 32 subfolder levels, with at most 100 warnings. Cancellation retains partial results for confirmation. The queue limit remains 200 archives per batch.

New workflow tools: read-only archive previews, dictionary groups with per-task selection, and recovery task records under History. Preview builds a temporary local index of the complete directory, displaying 100 entries per page. Apply path, file/directory and extension filters to search all entries; selections persist across pages, and selecting matches includes every matching page. Encrypted listings use the known password entered on the extraction page. Reading can be cancelled; closing the panel releases its index, and abandoned session indexes are cleaned on next launch. Listings exceeding 512 MiB or one million entries fail explicitly rather than presenting partial results. Previews never extract files or expand nested archives.

**Check duplicate archives** is available for the current archive and selected waiting queue items (up to 200). It compares full-content SHA-256 fingerprints, including all volumes, against this batch and local successful extraction history. Renamed or moved copies are recognized. Results contain prior paths and timestamps, never passwords; available historical output folders can be opened. Tasks remain queued unless explicitly removed, and files are never deleted. Checks can be cancelled while retaining completed results; missing, unreadable or changed sources are reported. Results are a snapshot: a prior extraction does not prove all nested archives completed, and an existing output folder does not prove its contents remain unchanged.

From the preview, select files or directory subtrees and choose **Extract selected**. Output goes into a fresh `ArcRecall-selected-*` folder under your chosen parent, preserving internal paths. Failed or cancelled extraction cleans up its partial output. Archives with more than 5,000 entries support selection too, with a limit of 100,000 selected/expanded entries per extraction plus size and disk-space limits. The complete directory is re-read before extraction; links, unsafe paths or duplicate paths anywhere in it block selection, including entries on other pages. It uses the supplied password without dictionary recovery, nested extraction or layout cleanup, and saves task records. **Check integrity** tests the entire archive with 7-Zip without extracting to an output folder; encrypted entries require the correct password. Failures may indicate a wrong password, missing volumes or corruption. Both operations can be cancelled. Split archives and LZ4 wrappers may need temporary working copies; nested archive contents are not separately checked.

Candidates may belong to multiple groups. Adding or importing while a group is selected assigns candidates to that group; removing membership or deleting a group preserves the candidates. Groups are included in dictionary backups; restoring an older backup clears existing groups. Known and locally remembered passwords still take precedence over the selected dictionary. A missing group must be reselected and never silently falls back to the full dictionary.

Task records cover recovery, compression, selective extraction, and individual/batch integrity checks. Search by literal filename/path, operation, status, and local calendar dates before pagination. Apply the search form before exporting; JSON/CSV exports include all matching records (up to 10,000 records / 64 MiB), with paths excluded by default and no passwords. Confirm bulk deletion of selected records without deleting source/output files; running records are retained. Failed items from a historical batch check can be checked again as a new task.

Unified `.arcrecall` backups include dictionaries, groups, protected password history, processing presets, task records, and general update/logging/recovery settings. They exclude password-search checkpoints, queues, engine paths, AI configuration and credentials, and default compression passwords. Restores preview the frozen snapshot, create a full safety backup, and roll back on failure or an interrupted restore at the next startup. Legacy database backups still restore only dictionary/history data. Protected history passwords require the original Windows account.

Automatic backup management under Settings → Data is off by default. Choose a local directory, daily/weekly frequency, and 1–100 retained copies. The native application checks once per minute while running, waits for idle time, and catches up at the next startup; it does not wake a closed application. Failures retain old files and retry no sooner than five minutes later. Only after a successful backup does retention remove unchanged, registered automatic backups in the currently configured directory. Manual backups, restore safety backups, other files, and previous directories are preserved. The list supports refresh, locating files, and restore preview. Run now uses the saved policy, including retention. Scheduling configuration and the ownership catalog remain local in `backup-management.db` and are excluded from portable backups.

ArcRecall is a local archive tool for identifying file formats, creating copies with correct extensions, and recursively extracting nested archives. Decryption relies on known passwords and dictionary candidates, with dictionary verification at the core of the current workflow. Brute-force modes and other exhaustive password-search features will not be added.

## Download and use

Choose a Windows x64 installer from [GitHub Releases](https://github.com/ZhongYanZhiShi/ArcRecall/releases). macOS / Linux distribution packages are not yet verified.

| Edition | Filename                                | When to use                                                                                                     |
| ------- | --------------------------------------- | --------------------------------------------------------------------------------------------------------------- |
| Basic   | `ArcRecall_VERSION_x64-basic-setup.exe` | Excludes offline engine resources; upgrade an existing full installation or use engines you configured yourself |
| Full    | `ArcRecall_VERSION_x64-full-setup.exe`  | Includes offline engine resources; recommended for first installation, offline use, or restoring resources      |

Both editions provide the same application features. Installers reuse the existing installation directory and overwrite the application while retaining deployed engines, offline resources, settings, dictionaries, and history. There is no need to uninstall first. In-app updates download the smaller basic edition. To add or update offline resources, install the full edition of the same version and deploy its engines.

1. The full engine edition includes offline resources. Open Settings → Recovery engines and deploy them if their status is pending. Confirm the engines are ready; choose CPU only if no GPU is available.
2. For dictionary-based recovery, import a candidate password file or add candidates manually on the Dictionary page first.
3. Drop an archive, enter a known password if available, and start recovery and extraction.
4. Open the output directory when finished. Add unfinished archives to the retry queue as needed.

## Features

**Background tasks** settings persist across restarts and unified backups; both options default to off. On Windows, low-load mode applies to subsequently started external engines: each process group gets a 25% CPU quota and below-normal priority, while Hashcat uses its lighter workload profile. This does not cap the UI process or GPU utilization, and concurrent groups have separate quotas. Processing may take longer. Prevent automatic sleep requests system availability only while tasks are active and releases it after completion, failure, cancellation, safe exit, or disabling the option. The display can still turn off; explicit sleep, lid actions and Windows power policies take precedence. Older backups without these preferences preserve the current local values.

Password searches can be resumed from **Continue password recovery** on the extraction page. 7-Zip continues after the last verified candidate; Hashcat 7.1.2 and John use native restore files, with a retained complete copy in case a write is interrupted. Unsaved batches can be repeated; an engine without a checkpoint starts from its beginning. Resuming validates the entire volume set, frozen dictionary snapshot, executable and arguments. Later global dictionary/group changes do not change that snapshot. Root and nested archives have independent checkpoints; a nested entry resumes that archive directly and needs its source to remain at the original path. Extraction output is not a checkpoint; occupied destinations get a new directory. Cancellation, exit and failures retain available materials; success or dictionary exhaustion removes them. Local `recovery-checkpoints` storage contains candidate passwords and possibly engine results, is excluded from unified backups/reports, and can be explicitly deleted without deleting the source archive.

During dictionary recovery, 7-Zip shows the current candidate index and checked count; John shows its reported percentage and candidate range; Hashcat shows computation progress, speed, and estimated remaining time. Candidate previews are hidden by default and can be revealed with the eye button. They stay in live task state and are excluded from events, logs, and exported reports. Parallel engine progress does not identify a single candidate.

- Identify formats from file contents and create copies with correct extensions, leaving originals unchanged.
- Extract nested archives recursively, verify known passwords, and recover passwords using local dictionaries.
- Process batches with cancellation, retry, and optional task queue persistence.
- Save recovery history, export JSON / CSV reports, and back up dictionaries and history.
- Create 7z / ZIP archives with optional passwords.
- Save compression presets and naming templates, and prepare a new compression draft from task records.

Compression presets store format, level, filename encryption, output directory, the open-on-completion option, and a naming template (up to 100 presets). Templates support `{name}` and the local `{date}`. Sources, passwords, credential references, and AI settings are excluded. Applying a preset checks that its output directory still exists; overwriting or deleting a preset requires confirmation.

Compression records can replace the current draft after confirmation, without starting a task. Missing sources must be removed or reselected, and missing output directories must be reselected. Encrypted retries require a freshly entered and confirmed password; saved credentials are not used automatically. Existing output files are preserved with collision-safe naming. Older records without compression parameters cannot restore a draft. Retried drafts default to no AI naming and no automatic output-folder opening.

New unified backups use version 3 and include compression presets, automatic-verification options, and separate compression and verification outcomes. Versions 1 and 2 remain readable; older presets default to no automatic verification. Version 1 and legacy database restores preserve local compression presets. Automatic and pre-restore safety backups include these fields too. Presets are stored in `compression-presets.db`.

Compression supports one archive containing all sources or a separate archive per source. Separate compression uses the preset's `{name}` / `{date}` template, without AI naming. Start immediately or enqueue first to reorder waiting items. The queue holds up to 200 items, continues after failures, supports pause after the current item, cancellation with waiting items retained, removal, and requeuing failed items. Switching pages does not stop it. Optional queue memory restores waiting items after restart and requires manual continuation; interrupted entries need explicit requeueing. Encrypted items use the password selected for the current run; passwords are excluded from queue snapshots. Automatic folder opening occurs once at batch completion.

Optional post-compression verification tests the output using the current password. Compression and verification outcomes are recorded separately; failed or cancelled checks preserve the generated archive. Task records offer independent output verification with a fresh password and a separate check record. Requeuing a failed compression item creates a new archive; use independent verification to avoid recompression. Nested archives are not recursively tested.

Supports content detection and recursive extraction for 7z, ZIP / ZIP64, RAR3 / RAR5, TAR, GZIP and XZ. Encrypted formats support known passwords and candidate dictionaries, with these limits:

| Format          | Volume support and limits                                                                             |
| --------------- | ----------------------------------------------------------------------------------------------------- |
| 7z              | Supports contiguous numbered volumes                                                                  |
| ZIP / ZIP64     | Supports `.z01 … .zip` and `.zip.001 …` volumes                                                       |
| RAR3 / RAR5     | Supports `.partN.rar` and legacy `.rar / .r00 …` sets; encryption variants depend on engine support   |
| TAR / GZIP / XZ | Content detection despite misleading extensions and nested extraction; no encryption in these formats |
| LZ4 Frame       | Only unwraps supported inner archives                                                                 |

Split archives require a complete volume set. Creating numbered split archives is supported. Password recovery is not guaranteed; GPU recovery requires a usable Hashcat device.

RAR import accepts any volume and groups the complete set for scanning, previews, fingerprints and repaired copies. Consistent disguised suffixes work when `.partN` numbering is retained. Headers and numbering detect missing, duplicate, swapped or corrupt volumes; encrypted headers require a correct password and a whole-archive integrity check. Completely anonymous RAR volumes cannot be ordered automatically. TAR/GZIP/XZ retain the existing extraction limits; recursive mode also expands nested TAR and encrypted archives, while disabling recursion extracts only the current layer. TAR detection validates its header checksum. Unnamed XZ/GZIP streams appear in previews with a placeholder and require whole-archive extraction. Corrupt unencrypted formats never fall through to dictionary recovery.

Nested scanning skips directories with more than 10 direct files and their subdirectories by default. Adjust this under Settings → Recovery engines, or rescan from the most recent task's results in the current session.

After successful extraction, newly created empty directory chains are removed from the deepest level outward by default. Disable this under Settings → Recovery engines → Smart empty-folder cleanup. Removal is nonrecursive. Each archive's output root, pre-existing directories, directory links, directories with NTFS named data streams, and directories containing any files (including hidden and zero-byte files) are preserved. Files are not moved and directory levels are not merged. Task results show the cleanup count; directories that cannot be reliably checked or removed, or remain unprocessed after cancellation, are retained.

**Remove redundant nested folders** is enabled by default alongside empty-folder cleanup. It only folds a leading chain of at least two single-child directories whose names exactly match the archive name without its final extension, retaining one original named directory. For example, `project.zip` containing `output/project/project/src/main` becomes `output/project/src/main`. A single named directory, ordinary date or chapter hierarchies, different names, siblings and payload branches are preserved; approximate names are never guessed. Entirely empty chains are left to the independent cleanup setting. Pre-existing output directories and trees containing links or NTFS directory data streams are preserved. Folding happens before nested archive discovery, never overwrites an occupied destination, and revalidates the structure after moving. Failed moves are rolled back when possible; otherwise, all contents are retained and their location is shown in task details. Both settings are independent and persisted. Repeated names can still carry meaning that the application cannot infer; disable folding if every original path must remain intact.

## Local development

Requires stable Rust, Node.js 22.12+ (22.x) or 24+, pnpm 10+, mise, and the [Tauri platform prerequisites](https://v2.tauri.app/start/prerequisites/). See [mise.toml](./mise.toml) for pinned tool versions.

```powershell
git clone https://github.com/ZhongYanZhiShi/ArcRecall.git
cd ArcRecall
mise install
pnpm install
pnpm dev
```

Build the full engine edition:

```powershell
pnpm desktop:build
```

Use `pnpm desktop:build:basic` to build the basic edition. For signed local packaging, `pnpm package` creates both EXE installers, their `.sig` files, and a `latest.json` pointing to the basic edition in `artifacts/package-vVERSION-*`.

`pnpm dev` starts the desktop app. Use `pnpm dev:web` for browser preview, which is for UI development; file processing requires the desktop app. See the [contribution guide](./CONTRIBUTING.en.md) for project structure and development checks.

## Contributing and license

[Issues](https://github.com/ZhongYanZhiShi/ArcRecall/issues) and pull requests are welcome. See the [contribution guide](./CONTRIBUTING.en.md).

Licensed under [Apache License 2.0](./LICENSE). Only process files you own or are authorized to access.

## Archive diagnostics and desktop integration

- Volume diagnostics list discovered parts, numbering gaps, naming warnings and analysis errors. Recheck after adding missing files. Encrypted RAR headers and volume data still require whole-archive integrity verification; continuous names alone are insufficient.
- Disk preflight compares the outer archive's declared size with available output space. Settings → Application exposes per-task limits (default: 100 GiB, 100,000 entries and 5 nested levels). Runtime monitoring retains a 256 MiB disk reserve; nested expansion cannot be fully predicted.
- Recent recovery results include a nested archive tree with output locations, outcomes and retry actions. The tree is currently session-only.
- Compression accepts a volume size in MiB for 7z and ZIP. Numbered parts are published together in a new `-volumes` directory without replacing existing output. A complete temporary archive is built before splitting, so extra disk space is required. Presets, batch compression, retry drafts and post-compression verification retain this option.
- Optional compression queue memory persists paths, parameters and states locally, never passwords. Restart validates sources and output directories and requires manual continuation; interrupted entries require explicit requeueing. Queue memory is excluded from unified backups.
- Windows context-menu integration can be enabled or disabled under Settings → Application. It uses the current user's registry, may appear under “Show more options” on Windows 11, and routes requests to an existing instance. New installations show a recommended-settings window on first launch; upgrades with existing settings skip it. Menu configuration and onboarding state are local-only.
