import {
  startCompression,
  getCompressionStatus,
  cancelCompression,
} from "@/lib/compression"
import { createCompressionQueue } from "@/lib/compression-queue"
import { createQueueMemory } from "@/lib/queue-journal"
import { invoke } from "@tauri-apps/api/core"
import { isDesktopRuntime } from "@/lib/runtime"

export const compressionQueue = createCompressionQueue({
  ready: (): boolean => compressionQueueMemory.getSnapshot().ready,
  checkpoint: (): Promise<boolean> => compressionQueueMemory.flush(),
  start: startCompression,
  status: getCompressionStatus,
  cancel: cancelCompression,
  wait: () => new Promise((resolve) => setTimeout(resolve, 650)),
})

function compressionJournalItems() {
  return compressionQueue.getSnapshot().items.map((item) => ({
    id: item.id,
    state: item.state,
    taskId: item.taskId ?? null,
    passwordRequired: item.passwordRequired,
    request: {
      sources: item.request.sources,
      baseName: item.request.baseName,
      outputDirectory: item.request.outputDirectory ?? null,
      format: item.request.format,
      level: item.request.level,
      encryptFileNames: item.request.encryptFileNames ?? false,
      verifyAfterCompression: item.request.verifyAfterCompression ?? false,
      volumeSizeMib: item.request.volumeSizeMib ?? null,
    },
  }))
}

export const compressionQueueMemory = createQueueMemory({
  capture: compressionJournalItems,
  subscribe: compressionQueue.subscribe,
  restore: (items) => compressionQueue.restore(items),
  load: () =>
    isDesktopRuntime()
      ? invoke<{
          enabled: boolean
          items: ReturnType<typeof compressionJournalItems>
        }>("compression_queue_load")
      : Promise.resolve({ enabled: false, items: [] }),
  save: (enabled, items) =>
    invoke<void>("compression_queue_save", { enabled, items }),
})
