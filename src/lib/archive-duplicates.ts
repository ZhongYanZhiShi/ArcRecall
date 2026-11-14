import { invoke } from "@tauri-apps/api/core"

export type ArchiveDuplicate = {
  path: string
  sameAs: string | null
  previous: {
    archivePath: string | null
    outputDirectory: string | null
    verifiedAtMs: number
  } | null
  outputAvailable: boolean
  error: string | null
}
export type ArchiveDuplicateReport = {
  items: ArchiveDuplicate[]
  cancelled: boolean
}

export function checkArchiveDuplicates(
  id: string,
  paths: string[]
): Promise<ArchiveDuplicateReport> {
  return invoke("archive_duplicates_check", { id, paths })
}
export function cancelDuplicateCheck(id: string): Promise<void> {
  return invoke("archive_duplicates_cancel", { id })
}
