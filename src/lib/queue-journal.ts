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
  type Failure = "load" | "enable" | "disable" | "save"
  let state = {
    ready: false,
    enabled: false,
    saving: false,
    restored: 0,
    error: null as string | null,
    failure: null as Failure | null,
  }
  let initialization: Promise<void> | undefined
  let transition: Promise<void> | undefined
  let writing: Promise<void> | undefined
  let confirmed: string | undefined
  let observed: string | undefined
  const listeners = new Set<() => void>()
  const publish = (update: Partial<typeof state>) => {
    state = { ...state, ...update }
    listeners.forEach((listener) => listener())
  }

  async function load() {
    publish({ ready: false })
    try {
      const journal = await adapter.load()
      // restore rejects a non-empty session, preserving edits after a read failure.
      if (journal.enabled) adapter.restore(journal.items)
      confirmed = JSON.stringify(adapter.capture())
      observed = confirmed
      publish({
        enabled: journal.enabled,
        restored: journal.items.length,
        ready: true,
        error: null,
        failure: null,
      })
    } catch (error) {
      publish({ ready: true, error: String(error), failure: "load" })
    }
  }

  function capture() {
    const items = adapter.capture()
    return { items, serialized: JSON.stringify(items) }
  }

  async function write(
    enabled: boolean,
    failure: Failure,
    { items, serialized } = capture()
  ) {
    observed = serialized
    publish({ saving: true })
    try {
      await adapter.save(enabled, items)
      confirmed = enabled ? serialized : undefined
      publish({
        enabled,
        restored: enabled ? state.restored : 0,
        error: null,
        failure: null,
      })
    } catch (error) {
      // The file may have changed even if the acknowledgement was lost.
      confirmed = undefined
      publish({ error: String(error), failure })
      throw error
    } finally {
      publish({ saving: false })
    }
  }

  // Capture again after each write, even if edits reverted to an older value.
  function saveChanges(snapshot = capture()): Promise<void> | undefined {
    if (writing) return writing
    if (confirmed === snapshot.serialized) return
    writing = write(true, "save", snapshot).then(
      () => {
        writing = undefined
        return saveChanges()
      },
      (error) => {
        writing = undefined
        throw error
      }
    )
    return writing
  }

  adapter.subscribe(() => {
    if (state.ready && state.enabled && state.failure !== "disable") {
      // Status polling and stop controls can notify without changing persisted data.
      const current = capture()
      if (current.serialized === observed) return
      observed = current.serialized
      void saveChanges(current)?.catch(() => {})
    }
  })

  async function changePreference(enabled: boolean) {
    if (writing) await writing.catch(() => {})
    await write(enabled, enabled ? "enable" : "disable")
    if (enabled) await saveChanges()
  }

  async function setEnabled(enabled: boolean) {
    while (transition) await transition.catch(() => {})
    if (!state.ready) return
    if ((state.failure === "load" || state.failure === "disable") && enabled)
      throw new Error(state.error!)
    publish({ ready: false })
    transition = changePreference(enabled)
    try {
      await transition
    } finally {
      transition = undefined
      publish({ ready: true })
    }
  }

  async function flush(): Promise<boolean> {
    if (!state.ready) {
      initialization ??= load()
      await initialization
    }
    for (;;) {
      while (transition) await transition
      if (state.failure && state.failure !== "save")
        throw new Error(state.error!)
      if (!state.enabled) return false
      const pending = saveChanges()
      if (!pending) return true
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
      initialization ??= load()
      return initialization
    },
    async retry() {
      if (!state.ready || state.saving) return
      switch (state.failure) {
        case "load":
          initialization = load()
          return initialization
        case "enable":
          return setEnabled(true)
        case "disable":
          return setEnabled(false)
        case "save":
          await flush()
      }
    },
    setEnabled,
    flush,
  }
}
