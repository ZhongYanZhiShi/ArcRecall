import type { QueueItem, QueueSnapshot } from "./recovery-queue"

export type JournalItem = Pick<
  QueueItem,
  "id" | "path" | "state" | "stamp" | "blockedReason"
> & {
  options?: {
    outputDirectory?: string | null
    exactOutputDirectory?: string | null
    recursive?: boolean
    dictionaryGroup?: string | null
    computeMode?: "gpuPreferred" | "cpuOnly"
    openWhenDone?: boolean
  }
}
export type Journal = { version: 1; enabled: boolean; items: JournalItem[] }

/** An allowlist: never spread a task/options object into a persisted record. */
export function journalItems(snapshot: QueueSnapshot): JournalItem[] {
  return snapshot.items.map(
    ({ id, path, state, options, stamp, blockedReason }) => ({
      id,
      path,
      state,
      stamp,
      blockedReason,
      options: options
        ? {
            outputDirectory: options.outputDirectory,
            exactOutputDirectory: options.exactOutputDirectory,
            recursive: options.recursive,
            computeMode: options.computeMode,
            dictionaryGroup: options.dictionaryGroup,
            openWhenDone: options.openWhenDone,
          }
        : undefined,
    })
  )
}

export function createQueueJournal(
  queue: {
    getSnapshot: () => QueueSnapshot
    restore: (items: QueueItem[]) => void
    subscribe: (listener: () => void) => () => void
  },
  api: {
    load: () => Promise<Journal>
    save: (enabled: boolean, items: JournalItem[]) => Promise<void>
  }
) {
  return createQueueMemory({
    ...api,
    capture: () => journalItems(queue.getSnapshot()),
    restore: (items) =>
      queue.restore(
        items.map((item) => ({ ...item, task: null, error: null }))
      ),
    subscribe: queue.subscribe,
  })
}

export function createQueueMemory<Item>(adapter: {
  capture: () => Item[]
  restore: (items: Item[]) => void
  subscribe: (listener: () => void) => () => void
  load: () => Promise<{ enabled: boolean; items: Item[] }>
  save: (enabled: boolean, items: Item[]) => Promise<void>
}) {
  let state = {
    ready: false,
    enabled: false,
    saving: false,
    restored: 0,
    error: null as string | null,
  }
  let initialization: Promise<void> | undefined
  let transition: Promise<void> | undefined
  let writes = Promise.resolve()
  let previous = ""
  const listeners = new Set<() => void>()
  const publish = (update: Partial<typeof state>) => {
    state = { ...state, ...update }
    listeners.forEach((listener) => listener())
  }
  const save = (enabled: boolean, items: Item[], serialized: string) => {
    previous = serialized
    const next = writes.catch(() => {}).then(() => adapter.save(enabled, items))
    writes = next
    publish({ saving: true })
    void next.then(
      () => {
        if (writes === next) publish({ saving: false, error: null })
      },
      (error: unknown) => {
        if (writes === next) publish({ saving: false, error: String(error) })
      }
    )
    return next
  }
  const saveChanges = () => {
    const items = adapter.capture()
    const serialized = JSON.stringify(items)
    if (serialized !== previous) return save(true, items, serialized)
  }
  const onQueueChange = () => {
    if (state.ready && state.enabled) void saveChanges()?.catch(() => {})
  }
  adapter.subscribe(onQueueChange)

  async function changePreference(enabled: boolean) {
    const items = adapter.capture()
    await save(enabled, items, JSON.stringify(items))
    publish({ enabled, restored: enabled ? state.restored : 0 })
    // Queue edits can arrive during both the first write and any catch-up write.
    while (enabled) {
      const pending = saveChanges()
      if (!pending) break
      await pending
    }
  }
  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
    initialize() {
      initialization ??= adapter
        .load()
        .then((journal) => {
          if (journal.enabled) adapter.restore(journal.items)
          previous = JSON.stringify(adapter.capture())
          publish({
            enabled: journal.enabled,
            restored: journal.items.length,
            ready: true,
          })
        })
        .catch((error: unknown) => {
          publish({ ready: true, error: String(error) })
        })
      return initialization
    },
    async setEnabled(enabled: boolean) {
      while (transition) await transition.catch(() => {})
      if (!state.ready) return
      publish({ ready: false })
      transition = changePreference(enabled)
      try {
        await transition
      } finally {
        transition = undefined
        publish({ ready: true })
        onQueueChange()
      }
    },
    async flush() {
      await initialization
      if (transition) await transition
      if (!state.enabled) return false
      await writes
      return true
    },
  }
}
