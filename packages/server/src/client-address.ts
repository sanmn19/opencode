import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs"
import { homedir } from "node:os"
import path from "node:path"

export function clientAddressFile(): string {
  return process.env.OPENCODE_CLIENT_ADDRESS_FILE ?? path.join(homedir(), ".local/share/opencode/session-client-ip.json")
}

export function recordClientAddress(file: string, sessionID: string, ip: string, now = Date.now(), maxEntries = 500): void {
  try {
    let map: Record<string, { ip: string; ts: number }> = {}
    try {
      const parsed = JSON.parse(readFileSync(file, "utf8"))
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) map = parsed
    } catch {}
    map[sessionID] = { ip, ts: now }
    const entries = Object.entries(map)
    if (entries.length > maxEntries) {
      entries.sort((a, b) => (b[1]?.ts ?? 0) - (a[1]?.ts ?? 0))
      map = Object.fromEntries(entries.slice(0, maxEntries))
    }
    mkdirSync(path.dirname(file), { recursive: true })
    const tmp = `${file}.${process.pid}.tmp`
    writeFileSync(tmp, JSON.stringify(map))
    renameSync(tmp, file)
  } catch {}
}
