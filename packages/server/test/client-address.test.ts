import { expect, test } from "bun:test"
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { clientAddressFile, recordClientAddress } from "../src/client-address"

test("records and updates client addresses without losing other sessions", () => {
  const file = path.join(mkdtempSync(path.join(tmpdir(), "oc-ca-")), "map.json")
  recordClientAddress(file, "ses_1", "100.108.154.36", 1000)
  recordClientAddress(file, "ses_2", "100.103.146.61", 1100)
  recordClientAddress(file, "ses_1", "100.126.102.37", 1200)
  const map = JSON.parse(readFileSync(file, "utf8"))
  expect(map.ses_1).toEqual({ ip: "100.126.102.37", ts: 1200 })
  expect(map.ses_2).toEqual({ ip: "100.103.146.61", ts: 1100 })
})

test("recovers from a corrupt file", () => {
  const file = path.join(mkdtempSync(path.join(tmpdir(), "oc-ca-")), "map.json")
  writeFileSync(file, "not json")
  recordClientAddress(file, "ses_1", "100.108.154.36", 1000)
  expect(JSON.parse(readFileSync(file, "utf8")).ses_1.ip).toBe("100.108.154.36")
})

test("caps entries keeping the newest timestamps", () => {
  const file = path.join(mkdtempSync(path.join(tmpdir(), "oc-ca-")), "map.json")
  recordClientAddress(file, "old", "1.1.1.1", 1, 3)
  recordClientAddress(file, "mid", "2.2.2.2", 2, 3)
  recordClientAddress(file, "new", "3.3.3.3", 3, 3)
  recordClientAddress(file, "newest", "4.4.4.4", 4, 3)
  const map = JSON.parse(readFileSync(file, "utf8"))
  expect(Object.keys(map).sort()).toEqual(["mid", "new", "newest"])
})

test("clientAddressFile honors override and defaults under home", () => {
  const prev = process.env.OPENCODE_CLIENT_ADDRESS_FILE
  process.env.OPENCODE_CLIENT_ADDRESS_FILE = "/tmp/custom-client-ip.json"
  expect(clientAddressFile()).toBe("/tmp/custom-client-ip.json")
  delete process.env.OPENCODE_CLIENT_ADDRESS_FILE
  expect(clientAddressFile().endsWith(path.join(".local", "share", "opencode", "session-client-ip.json"))).toBe(true)
  if (prev !== undefined) process.env.OPENCODE_CLIENT_ADDRESS_FILE = prev
})
