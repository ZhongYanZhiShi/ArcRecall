import {
  analyzeArchive,
  startRecovery,
  getRecoveryStatus,
  cancelRecovery,
  openOutputDirectory,
} from "@/lib/recovery"
import {
  createRecoveryQueue,
  uniqueArchivePaths,
  type ArchiveGroup,
} from "@/lib/recovery-queue"
import { createQueueJournal, type Journal } from "@/lib/queue-journal"
import { invoke } from "@tauri-apps/api/core"
import { isDesktopRuntime } from "@/lib/runtime"

export const recoveryQueue = createRecoveryQueue({
  analyze: analyzeArchive,
  start: startRecovery,
  status: getRecoveryStatus,
  cancel: cancelRecovery,
  openOutput: openOutputDirectory,
  wait: () => new Promise((resolve) => setTimeout(resolve, 700)),
  checkpoint: () => recoveryQueueJournal.flush(),
})

export async function enqueueArchiveFiles(paths: readonly string[]) {
  const sources = uniqueArchivePaths(paths)
  if (!sources.length)
    return { added: 0, merged: 0, skipped: 0, repaired: 0, incomplete: 0 }
  const groups = await invoke<ArchiveGroup[]>("archive_group_paths", {
    paths: sources,
  })
  const { added, repaired } = recoveryQueue.enqueueGroups(groups)
  return {
    added,
    repaired,
    incomplete: groups.filter((group) => group.warning).length,
    merged: groups.some((group) => group.volumePaths.length > 1)
      ? sources.length - groups.length
      : 0,
    skipped: groups.length - added - repaired,
  }
}

export const recoveryQueueJournal = createQueueJournal(recoveryQueue, {
  load: () =>
    isDesktopRuntime()
      ? invoke<Journal>("recovery_queue_load")
      : Promise.resolve({ version: 1, enabled: false, items: [] }),
  save: (enabled, items) => invoke("recovery_queue_save", { enabled, items }),
})
