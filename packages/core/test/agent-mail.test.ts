import { describe, expect } from "bun:test"
import { Effect } from "effect"
import { AbsolutePath } from "@opencode/core/schema"
import { Agent } from "@opencode/core/agent"
import { AgentMail } from "@opencode/core/agent-mail"
import { Bus } from "@opencode/core/bus"
import { Database } from "@opencode/core/database/database"
import { Session } from "@opencode/core/session"
import { SessionExecution } from "@opencode/core/session/execution"
import { SessionInbox } from "@opencode/core/session/inbox"
import { SessionProjector } from "@opencode/core/session/projector"
import { SessionStore } from "@opencode/core/session/store"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { testEffect } from "./lib/effect"

const layer = AppNodeBuilder.build(
  LayerNode.group([
    Database.node,
    Bus.node,
    SessionProjector.node,
    SessionInbox.node,
    SessionStore.node,
    Session.node,
  ]),
  [
    Bus.node.replace(Bus.configured({ persist: true })),
    SessionExecution.node.replace(SessionExecution.noopLayer),
  ],
)

const it = testEffect(layer)
const directory = AbsolutePath.make("/project")

const createSession = (agent: string) =>
  Effect.gen(function* () {
    const sessions = yield* Session.Service
    return yield* sessions.create({
      location: { directory },
      agent: Agent.ID.make(agent),
    })
  })

function failureFrom(exit: unknown) {
  const cause = (exit as { cause?: { reasons?: Array<{ error?: unknown }>; failures?: Array<{ error?: unknown }> } })
    .cause ?? {}
  const reason = (cause.reasons ?? cause.failures ?? []).find((item) => item?.error)
  return reason?.error as { _tag: string; message: string }
}

describe("AgentMail", () => {
  it.effect("admits an agent message as a synthetic inbox item", () =>
    Effect.gen(function* () {
      const sessions = yield* Session.Service
      const target = yield* createSession("build")
      const sender = yield* createSession("main")

      const result = yield* AgentMail.send(sessions, {
        sender: { sessionID: sender.id, agent: Agent.ID.make("main") },
        to: target.id,
        text: "build finished",
      })

      expect(result.target).toBe(target.id)
      expect(result.delivery).toBe("delivered")
      const inbox = yield* sessions.inbox(target.id)
      expect(inbox).toHaveLength(1)
      expect(inbox[0]?.type).toBe("synthetic")
      if (inbox[0]?.type === "synthetic") {
        expect(inbox[0].payload.metadata?.source).toBe("agent-message")
        expect(inbox[0].payload.text).toContain("[agent-message")
        expect(inbox[0].payload.text).toContain("build finished")
      }
    }),
  )

  it.effect("bounces unknown targets, self-sends, and oversize text", () =>
    Effect.gen(function* () {
      const sessions = yield* Session.Service
      const target = yield* createSession("build")
      const sender = { sessionID: target.id, agent: Agent.ID.make("main") }

      const unknown = yield* AgentMail.send(sessions, { sender, to: "nope-agent", text: "hi" }).pipe(Effect.exit)
      if (unknown._tag === "Success") throw new Error("expected UnknownTarget")
      expect(failureFrom(unknown)._tag).toBe("AgentMail.UnknownTarget")

      const self = yield* AgentMail.send(sessions, { sender, to: target.id, text: "hi" }).pipe(Effect.exit)
      if (self._tag === "Success") throw new Error("expected SelfSend")
      expect(failureFrom(self)._tag).toBe("AgentMail.SelfSend")

      const big = yield* AgentMail.send(sessions, { sender, to: target.id, text: "x".repeat(16 * 1024 + 1) }).pipe(Effect.exit)
      if (big._tag === "Success") throw new Error("expected TooLarge")
      expect(failureFrom(big)._tag).toBe("AgentMail.TooLarge")
    }),
  )

  it.effect("resolves an agent name and lists it in the registry", () =>
    Effect.gen(function* () {
      const sessions = yield* Session.Service
      const target = yield* createSession("build")
      const sender = yield* createSession("main")

      const result = yield* AgentMail.send(sessions, {
        sender: { sessionID: sender.id, agent: Agent.ID.make("main") },
        to: "build",
        text: "coordinating",
      })
      expect(result.target).toBe(target.id)

      const registry = yield* AgentMail.lookup(sessions, { agent: "build" })
      expect(registry.map((entry) => entry.sessionID)).toContain(target.id)
      expect(registry[0]?.status).toBe("idle")
    }),
  )
})
