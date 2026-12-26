[ArcRecall](../README.en.md) · [简体中文](./user-guide.md)

# ArcRecall user guide

New to ArcRecall? Start with the [quick start](../README.en.md#quick-start).

| Task                 | Sections                                                                                                                                                                                                                                                          |
| -------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Import and inspect   | [Scanning and volumes](#scanning-and-volumes) · [Preview and selective extraction](#preview-and-selective-extraction) · [Duplicates and integrity checks](#duplicates-and-integrity-checks)                                                                       |
| Extract and compress | [Extraction and folder cleanup](#extraction-and-folder-cleanup) · [Dictionaries and checkpoints](#dictionaries-and-checkpoints) · [Processing presets and queues](#processing-presets-and-queues) · [Compression and verification](#compression-and-verification) |
| History and settings | [Task records](#task-records) · [Backup and restore](#backup-and-restore) · [Desktop and background tasks](#desktop-and-background-tasks)                                                                                                                         |

## Scanning and volumes

### Add multiple archives

Drop several files on the extraction page, choose **Add batch**, or press `Ctrl + V` to paste one path per line. ArcRecall lists each volume set once, with its first volume and part count. The queue follows the order in which each set first appears. Identically named archives in different folders remain separate. Each set counts as one of the 200 archives allowed per batch.

Adding a queued archive again preserves the original task and its settings. After supplying missing volumes, add the set again to refresh its waiting entry. When the archive in the preview is already waiting, start extraction from the queue. To extract it separately, remove its waiting entry first.

### Import a folder

1. Choose **Scan folder** on the extraction page and decide whether to include subfolders. Scanning detects archives by content, skips links and junctions, and groups volumes into one entry.
2. Filter by path and select archives. Scanning flags invalid or unreadable candidates without extracting or testing the whole archive.
3. Confirm the import. New items use the current options. Existing items stay unchanged. Start the batch manually, with up to 200 items per batch.

A scan checks up to 20,000 entries, collects up to 1,000 archives, descends up to 32 levels, and displays up to 100 warnings. You can select partial results after cancellation or reaching a limit.

### Retry after adding missing volumes

Under the file name, choose **More tools** and then **Volume diagnostics** to review nearby parts, numbering gaps and naming errors. If the archive cannot be identified, the diagnostic button appears beside the error. Add missing parts to the same folder, recheck, then retry with the current options. A name collision creates a new output folder.

Keep all numbered 7z parts in one folder and select any volume, including `.7z.002`. ArcRecall finds the first volume and displays the part count. If a part is missing, the message names it. For example, if the folder contains only `data.7z.001` and `data.7z.003`, add `data.7z.002`. If the first volume is missing, restore it and recheck so ArcRecall can also check for missing parts at the end.

Other supported patterns include ZIP `.z01`, RAR `.partN.rar` and `.r00`. Run an integrity check even if the sequence looks complete.

RAR import accepts any volume and groups the complete set for scanning, previews, fingerprints and repaired copies. Consistent disguised suffixes work when `.partN` numbering is retained. Headers and numbering detect missing, duplicate, swapped or corrupt volumes; encrypted headers require a correct password and a whole-archive integrity check. Completely anonymous RAR volumes cannot be ordered automatically.

### TAR, GZIP and XZ

TAR/GZIP/XZ retain the existing extraction limits; recursive mode also expands nested TAR and encrypted archives, while disabling recursion extracts only the current layer. TAR detection validates its header checksum. Unnamed XZ/GZIP streams appear in previews with a placeholder and require whole-archive extraction. Corrupt unencrypted formats never fall through to dictionary recovery.

## Preview and selective extraction

### Search the entire archive

1. For encrypted listings, enter the known password on the extraction page before opening **Preview**. Preview reads the listing without extracting files or expanding nested archives.
2. Filter by path, file or directory type, and extension. Apply **Search all entries**.
3. Check individual entries or select all matches across pages. Each page shows 100 entries. Selections persist across pages.

The full listing uses a temporary local index. Cancel reading at any time. Closing the panel releases the index, and the next launch clears abandoned indexes. Listings over 512 MiB or one million entries fail without showing partial results.

### Extract selected files or folders

From the preview, select files or directory subtrees and choose **Extract selected**. Output goes into a fresh `ArcRecall-selected-*` folder under your chosen parent, preserving internal paths. Failed or cancelled extraction cleans up its partial output.

Each extraction allows up to 100,000 entries after expanding selected directories. Size and disk-space limits also apply.

The complete directory is re-read before extraction; links, unsafe paths or duplicate paths anywhere in it block selection, including entries on other pages. It uses the supplied password without dictionary recovery, nested extraction or layout cleanup, and saves task records. The selection can be cleared and extraction can be cancelled.

## Duplicates and integrity checks

| Goal                | Action                                                                          |
| ------------------- | ------------------------------------------------------------------------------- |
| Find earlier copies | **Check duplicate archives** compares content and history                       |
| Test readability    | **Check integrity** tests the current archive. Test nested archives separately. |

### Find duplicates

**Check duplicate archives** is available for the current archive and selected waiting queue items (up to 200). It compares full-content SHA-256 fingerprints, including all volumes, against this batch and local successful extraction history. Renamed or moved copies are recognized. Results contain prior paths and timestamps, never passwords; available historical output folders can be opened.

Tasks remain queued unless explicitly removed, and files are never deleted. Checks can be cancelled while retaining completed results; missing, unreadable or changed sources are reported.

Results are a snapshot: a prior extraction does not prove all nested archives completed, and an existing output folder does not prove its contents remain unchanged.

### Test one archive

**Check integrity** uses 7-Zip to test the entire archive without writing extracted files to the output folder. Supply the correct password for encrypted entries. Wrong passwords, missing parts and corruption can all cause failures. You can cancel the check. Temporary copies for split archives and LZ4 wrappers are cleaned up afterward.

### Test a batch and retry failures

**Batch integrity checks** are available for selected scan results and queue items (up to 200 per batch). Checks run sequentially and continue after failures. Cancel while retaining completed results, retry only failed entries with a corrected password, or select only passing entries before confirming import. Retries retain other entries and their original check times. Split volumes are grouped.

Passwords are session-only and cleared from the input after completion; no dictionary search is performed. Results describe files at the time of checking, without separately checking nested archives.

Export JSON/CSV reports with optional file paths (off by default). Export before starting a new batch or exiting. Saved batch records remain available in **History → Task records**.

## Extraction and folder cleanup

### Check available space

Enter the password first for an encrypted listing. **Check extraction space** compares the outer archive's declared size with available output space. Set per-task limits under **Settings → Extraction and decryption → Scanning and safety limits**. Defaults are 100 GiB, 100,000 entries and 5 nested levels. Runtime monitoring retains a 256 MiB disk reserve; nested expansion cannot be fully predicted.

### Find skipped nested archives

Nested scanning skips directories with more than 10 direct files and their subdirectories by default. Adjust this under Settings → Extraction and decryption → Scanning and safety limits, or rescan from the most recent task's results in the current session.

The result tree shows each archive, its output folder, status and reason. Open a folder or queue an unfinished node for retry. The tree is saved under **History → Task records**. Older records are not backfilled.

### Preserve the original folder structure

> To preserve every folder and empty directory, turn off both **Remove redundant nested folders** and **Smart empty-folder cleanup** under **Settings → Extraction and decryption → Post-extraction cleanup**. Both default to on and can be changed independently.

After successful extraction, newly created empty directory chains are removed from the deepest level outward by default. Disable this under Settings → Extraction and decryption → Post-extraction cleanup → Smart empty-folder cleanup. Removal is nonrecursive. Each archive's output root, pre-existing directories, directory links, directories with NTFS named data streams, and directories containing any files (including hidden and zero-byte files) are preserved. Files are not moved and directory levels are not merged. Task results show the cleanup count; directories that cannot be reliably checked or removed, or remain unprocessed after cancellation, are retained.

**Remove redundant nested folders** is enabled by default alongside empty-folder cleanup. It only folds a leading chain of at least two single-child directories whose names exactly match the archive name without its final extension, retaining one original named directory.

For example, `project.zip` containing `output/project/project/src/main` becomes `output/project/src/main`. A single matching directory such as `src/main/java` in `src.zip`, ordinary date or chapter hierarchies, different names, siblings and payload branches are preserved; approximate names are never guessed. Entirely empty chains are left to the independent cleanup setting.

Pre-existing output directories and trees containing links or NTFS directory data streams are preserved. Folding happens before nested archive discovery, never overwrites an occupied destination, and revalidates the structure after moving. Failed moves are rolled back when possible; otherwise, all contents are retained and their location is shown in task details. Both settings are independent and persisted. Repeated names can still carry meaning that the application cannot infer; disable folding if every original path must remain intact.

## Dictionaries and checkpoints

ArcRecall uses one local dictionary. Upgrading or restoring an older backup preserves passwords and success counts. A password that belonged to multiple groups still appears only once. The upgrade removes old groups without creating a separate backup of group information. Existing presets and task records remain readable. Their former group settings no longer apply.

Remove and re-add any queued item that previously used a specific group. Saved checkpoints keep their original snapshots.

### Search and add passwords

Both switches are off on first use. The app remembers each setting separately on this device and restores it after a restart. These preferences store only the switch states.

- **Auto-add** sits inside the right end of the search field. Hover over the label or switch, or press Tab to focus the switch, to see **Auto-add if no exact match**. When enabled, clicking Search or pressing Enter saves the full input if there is no exact match. Partial matches still allow a new entry. Blank queries and refreshing the list do not add entries.
- **Remove spaces** in the Add passwords drawer strips ordinary and full-width spaces anywhere in each manually submitted line. Line breaks still separate entries. Searches and file imports preserve spaces.

### Read progress

During dictionary recovery, 7-Zip shows the current candidate index and checked count; John shows its reported percentage and candidate range; Hashcat shows computation progress, speed, and estimated remaining time. Candidate previews are hidden by default and can be revealed with the eye button. They stay in live task state and are excluded from events, logs, and exported reports. Parallel engine progress does not identify a single candidate.

### Resume an interrupted search

> Choose **Continue password recovery** on the extraction page to keep your progress. Retrying from task records starts over. Keep every volume in its original location.

Password searches can be resumed from **Continue password recovery** on the extraction page. 7-Zip continues after the last verified candidate; Hashcat 7.1.2 and John use native restore files, with a retained complete copy in case a write is interrupted. Unsaved batches can be repeated; an engine without a checkpoint starts from its beginning.

Resuming validates the entire volume set, frozen dictionary snapshot, executable and arguments. Later dictionary changes do not change that snapshot. Root and nested archives have independent checkpoints; a nested entry resumes that archive directly and needs its source to remain at the original path. Extraction output is not a checkpoint; occupied destinations get a new directory.

Cancellation, exit and failures retain available materials; success or dictionary exhaustion removes them.

To clear saved progress and dictionary snapshots for idle tasks, choose **Clear checkpoints** under **Continue password recovery** and confirm the count. This cannot be undone. Running tasks, source archives, extracted files and the dictionary are preserved.

Local `recovery-checkpoints` storage contains candidate passwords and possibly engine results, is excluded from unified backups/reports, and can be explicitly deleted without deleting the source archive.

## Processing presets and queues

### Reuse extraction settings

**Processing presets** save output location, recursive extraction, compute mode and whether to open the output when done, without passwords. Save up to 100 presets; replacing an existing name requires confirmation. Applying a preset checks that its output directory is still accessible. Presets affect current options and subsequent imports, preserving dedicated options on queued tasks. They are stored in `processing-presets.db` and included in unified backups.

### Reorder, pause or stop a batch

While idle or paused, use the arrows to reorder waiting items. Select files to remove them, check integrity or apply a preset to waiting items. Presets preserve session passwords and recalculate output locations. **Starting or resuming the batch processes all eligible waiting items, including unselected ones.**

Click **Details** beside a file to see its status, any error message and the processing log. Press Esc to return to the queue. Once all files succeed, click a filename to switch results. Expand **More tools** after processing to find presets and folder scanning.

- **Cancel current item** cancels that file and continues with the next one.
- **Pause after current item** lets the current archive finish and keeps the others queued. You can cancel the pause request or resume after the pause.
- **Stop batch** requests cancellation and keeps waiting items queued. If the native task has yet to start, the current item stays queued. During the saving stage, the current result is finalized.
- **Cancel task** appears for a single file or the last item in a batch.

Optional queue memory preserves ordering and processing options, but never passwords or engine progress; restarting still requires manual execution.

### If saving the queue fails

If saving queue memory fails before launch, both queues pause with the item waiting. Retry the save and continue manually. Resuming compression checks the existing task ID first if the job already started. A successful extraction keeps its output and the batch continues even if the history, dictionary counts, queue status or task record could only be partially saved. The result displays a warning.

## Compression and verification

### Choose how to compress

Combine all sources into one archive or create one archive per source. Separate archives use a naming template without AI naming. Start immediately or add items to the queue to reorder them.

### Save naming templates and presets

Compression presets store format, level, filename encryption, output directory, the open-on-completion option, and a naming template (up to 100 presets).

Templates support `{name}` and the local `{date}`. Sources, passwords, credential references, and AI settings are excluded. Applying a preset checks that its output directory still exists; overwriting or deleting a preset requires confirmation.

Example template: `{name}-{date}`. Leave out the extension. The app uses the selected format. `{name}` uses the current archive name or falls back to the first source name.

### Create split archives

For 7z or ZIP, enter a volume size of 1–1,048,576 MiB. Increase the volume size if the output would exceed 10,000 parts. Allow space for a complete temporary archive before splitting. Parts start at `.001` and appear together in a new `-volumes` folder once all parts are ready. Existing outputs are preserved. Failure or cancellation removes unpublished parts. This works with batches, presets, retry drafts and verification.

### Manage the compression queue

The queue runs up to 200 items in order and continues after failures. Pause after the current item or cancel it while keeping waiting items. Remove tasks or requeue failed and cancelled items. Automatic folder opening shows only the last successful output location when the batch finishes.

Encrypted items share the password entered or explicitly selected for this run. Confirm it again after a pause. Started tasks save results to task records.

By default the queue lasts for this session. Enable **Remember compression queue** to save paths, parameters and status locally, excluding passwords and credential references. Restart validates sources and destinations. Resume waiting items manually and review interrupted tasks before requeuing them. Disabling memory removes the saved queue without deleting archives. Unified backups exclude the queue.

### Handle failed verification

Post-compression verification is off by default and can be saved in a preset. It tests the whole output with the current password without testing nested archives separately. Compression and verification results are recorded separately. Failed, cancelled or interrupted checks retain the archive and show **Partial**, including for older records without modifying them.

| Goal                      | Action in task records                                                                            |
| ------------------------- | ------------------------------------------------------------------------------------------------- |
| Test the existing archive | **Verify output archive separately**. Supply a password if needed. A new check record is created. |
| Create another archive    | **Prepare to recompress**. Confirm draft replacement, review options and start manually.          |

Requeuing a compression job also creates another archive and keeps the previous output.

Compression records can replace the current draft after confirmation, without starting a task. Missing sources must be removed or reselected, and missing output directories must be reselected.

Encrypted retries require a freshly entered and confirmed password; saved credentials are not used automatically. Existing output files are preserved with collision-safe naming. Older records without compression parameters cannot restore a draft. Retried drafts default to no AI naming and no automatic output-folder opening.

## Task records

### Find and retry tasks

Open **History → Task records** to view recovery, compression, selective extraction and single or batch integrity checks. Records include paths, outcomes, durations and per-item batch results with check times. Cancelled, interrupted and failed startup attempts are included. Older tasks are not backfilled.

Records in `task-records.db` are backed up without passwords, live candidates or raw engine messages. Add recovery retries to the queue and start them manually. Selective extraction and checks can run again with a corrected password. Sources are revalidated and existing outputs are preserved. Retrying starts over. To resume password progress, use **Continue password recovery** instead.

### Filter, export and delete

Filter by filename or path, task type, status and local dates. Filters apply to all pages. Apply the search form before exporting; JSON/CSV exports include all matching records (up to 10,000 records / 64 MiB), with paths excluded by default and no passwords. Enable path inclusion if needed.

Confirm bulk deletion of selected records without deleting source/output files; running records are retained. Failed items from a historical batch check can be checked again as a new task.

## Backup and restore

### Create a unified backup

Create an `.arcrecall` file under **Settings → Data**. **Protected history passwords still require the original Windows account.**

| Scope    | Data                                                                                                                                                      |
| -------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Included | Local dictionary, recovery history, extraction and compression presets, task records, update, logging, extraction and background preferences              |
| Excluded | Checkpoints, queues, engine paths, AI settings and keys, AI naming preferences, default compression passwords, context menu settings and backup schedules |

### Review what will be replaced

Review the counts before confirming replacement. Restore uses the previewed snapshot even if the original backup changes. A safety backup is made first. Errors trigger rollback, and an interrupted restore rolls back at the next launch. Restored running tasks normally appear interrupted. If compression finished but verification was interrupted, the task appears as **Partial**. No task starts automatically. Legacy `.db` files replace only dictionaries and history.

New unified backups use version 3 and include compression presets, automatic-verification options, and separate compression and verification outcomes. Versions 1 and 2 remain readable; older presets default to no automatic verification. Version 2 replaces compression presets. Version 1 and legacy database restores preserve local compression presets. Automatic and pre-restore safety backups include these fields too. Presets are stored in `compression-presets.db`.

### Schedule automatic backups

Automatic backups are off by default. Under **Settings → Data → Automatic backup management**, choose a local directory, daily/weekly frequency, and 1–100 retained copies. The native application checks once per minute while running, waits for idle time, and catches up at the next startup; it does not wake a closed application.

Failures display the latest error, retain old files and retry no sooner than five minutes later. Only after a successful backup does retention remove unchanged, registered automatic backups in the currently configured directory. Manual backups, restore safety backups, other files, and previous directories are preserved.

The list supports refresh, locating files, and restore preview. Run now uses the saved policy, including retention. Scheduling preferences, recent status and the list of registered backups remain local in `backup-management.db` and are excluded from portable backups.

## Desktop and background tasks

### Enable the Explorer context menu

Under **Settings → General**, enable **Open with ArcRecall**, **Add to extraction queue** and **Check integrity** for the current user without administrator privileges. On Windows 11, look under **Show more options**. An existing instance using the same data directory receives requests and holds them while busy. New installations show recommended settings on first launch. Upgrades with existing settings skip this prompt. Menu and onboarding state stay local.

### Close the window or exit

Closing the window leaves tasks running in the system tray. Reopen the app there or choose **Exit and stop tasks** to quit safely. Recovery and compression send system notifications unless cancelled. Notifications omit passwords and paths and depend on system settings.

### Check for and install updates

Open **Settings → General → App updates** and select **Check for updates**. When a new version is available, select **Update now** to download and verify it. Once your tasks finish, select **Install and restart**. If a check or download fails, review the error and retry in the same panel. Builds without online updates link to the official download page.

Turning off automatic downloads keeps startup checks enabled. Downloads in progress continue, and you start future downloads manually. With automatic downloads enabled, the app also checks every six hours. Installation always requires confirmation.

### Reduce load and prevent automatic sleep

Preferences under **Settings → General → Background tasks** persist across restarts and unified backups; both options default to off. On Windows, low-load mode applies to subsequently started external engines: each process group gets a 25% CPU quota and below-normal priority, while Hashcat uses its lighter workload profile. This does not cap the UI process or GPU utilization, and concurrent groups have separate quotas. Processing may take longer.

Prevent automatic sleep requests system availability only while tasks are active and releases it after completion, failure, cancellation, safe exit, or disabling the option. The display can still turn off; explicit sleep, lid actions and Windows power policies take precedence.

Older backups without these preferences preserve the current local values.
