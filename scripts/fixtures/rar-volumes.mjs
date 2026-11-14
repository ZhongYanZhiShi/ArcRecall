import { writeFile } from "node:fs/promises"
import { join } from "node:path"

// Original stored-mode fixtures. Real 7-Zip validates checksums and extracts
// them before ArcRecall's integration tests use them.
const u16 = (value) => {
  const result = Buffer.alloc(2)
  result.writeUInt16LE(value)
  return result
}
const u32 = (value) => {
  const result = Buffer.alloc(4)
  result.writeUInt32LE(value >>> 0)
  return result
}
const crc = (bytes) => {
  let value = 0xffffffff
  for (const byte of bytes) {
    value ^= byte
    for (let i = 0; i < 8; i++)
      value = (value >>> 1) ^ (value & 1 ? 0xedb88320 : 0)
  }
  return ~value >>> 0
}
const vint = (value) => {
  const bytes = []
  do {
    const low = value & 127
    value = Math.floor(value / 128)
    bytes.push(low | (value ? 128 : 0))
  } while (value)
  return Buffer.from(bytes)
}
const b = (...parts) => Buffer.concat(parts.map((part) => Buffer.from(part)))
function block5(type, flags, fields, data = Buffer.alloc(0)) {
  const body = b(
    [type],
    vint(flags),
    flags & 2 ? vint(data.length) : [],
    fields
  )
  const encoded = b(vint(body.length), body)
  return b(u32(crc(encoded)), encoded, data)
}
function block3(type, flags, fields, data = Buffer.alloc(0)) {
  const body = b([type], u16(flags), u16(fields.length + 7), fields)
  return b(u16(crc(body) & 65535), body, data)
}
export async function writeRarVolumes(directory, format, old = false) {
  const contents = Buffer.from("stored multipart archive payload")
  const name = Buffer.from("payload.txt")
  const paths = []
  for (let i = 0; i < 3; i++) {
    const chunk = contents.subarray(i * 11, (i + 1) * 11)
    const last = i === 2
    const checksum = crc(last ? contents : chunk)
    const bytes =
      format === "rar5"
        ? b(
            [0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x01, 0],
            block5(1, 0, i === 0 ? [1] : [3, i]),
            block5(
              2,
              2 | (i ? 8 : 0) | (last ? 0 : 16),
              b(
                [4],
                vint(contents.length),
                vint(32),
                u32(checksum),
                [0, 0],
                vint(name.length),
                name
              ),
              chunk
            ),
            block5(5, 0, [last ? 0 : 1])
          )
        : b(
            [0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0],
            block3(0x73, 1 | (i ? 0 : 256) | (old ? 0 : 16), Buffer.alloc(6)),
            block3(
              0x74,
              0x8000 | (i ? 1 : 0) | (last ? 0 : 2),
              b(
                u32(chunk.length),
                u32(contents.length),
                [2],
                u32(checksum),
                u32(0),
                [20, 0x30],
                u16(name.length),
                u32(32),
                name
              ),
              chunk
            ),
            block3(0x7b, 8 | (last ? 0 : 1), u16(i))
          )
    const path = join(
      directory,
      old
        ? i
          ? `分卷.r${String(i - 1).padStart(2, "0")}`
          : "分卷.rar"
        : `[测试分组] 分卷.part${String(i + 1).padStart(2, "0")}.rar`
    )
    await writeFile(path, bytes)
    paths.push(path)
  }
  return paths
}
