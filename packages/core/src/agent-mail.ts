export * as AgentMail from "./agent-mail.js"

import { DateTime, Effect, Schema } from "effect"
import { Agent } from "@opencode/schema/agent"
import { Session } from "./session.js"
import { SessionMessage } from "./session/message.js"

const MAX_TEXT_BYTES = 16 * 1024
const RATE_LIMIT = 30
const RATE_WINDOW_MS = 60_000

const windows = new Map<string, number[]>()

export interface SendInput {
  readonly to: string
  readonly text: string
  readonly urgent?: boolean
  readonly replyTo?: SessionMessage.ID
  readonly sender: {
    readonly sessionID: Session.ID
    readonly agent: Agent.ID
  }
}

export interface DeliveryResult {
  readonly target: Session.ID
  readonly delivery: "delivered" | "queued"
}

export interface RegistryEntry {
  readonly sessionID: Session.ID
  readonly agent: Agent.ID
  readonly directory: string
  readonly title?: string
  readonly status: "busy" | "idle"
  readonly lastActive: number
}

export interface RegistryQuery {
  readonly agent?: string
  readonly directory?: string
  readonly status?: "busy" | "idle"
}

export class MessagingDisabled extends Schema.TaggedError<MessagingDisabled>()("AgentMail.MessagingDisabled", {
  message: Schema.String,
}) {}

export class UnknownTarget extends Schema.TaggedError<UnknownTarget>()("AgentMail.UnknownTarget", {
  message: Schema.String,
}) {}

export class SelfSend extends Schema.TaggedError<SelfSend>()("AgentMail.SelfSend", {
  message: Schema.String,
}) {}

export class TooLarge extends Schema.TaggedError<TooLarge>()("AgentMail.TooLarge", {
  message: Schema.String,
}) {}

export class RateLimited extends Schema.TaggedError<RateLimited>()("AgentMail.RateLimited", {
  message: Schema.String,
}) {}

const resolveTarget = (sessions: Session.Interface, to: string, sender: Session.ID) =>
  Effect.gen(function* () {
    if (to.startsWith("ses_")) {
      return yield* sessions
        .get(Session.ID.make(to))
        .pipe(
          Effect.catchTag("Session.NotFoundError", () => Effect.fail(new UnknownTarget({ message: `No session ${to}` }))),
        )
    }
    const all = (yield* sessions.list().pipe(Effect.orDie)).data
    const candidates = all
      .filter((session) => session.agent === Agent.ID.make(to) && session.id !== sender)
      .filter((session) => session.time.archived === undefined)
      .sort((a, b) => DateTime.toEpochMillis(b.time.updated) - DateTime.toEpochMillis(a.time.updated))
    if (candidates.length === 0) {
      const known = [
        ...new Set(
          all
            .filter((session) => session.agent !== undefined && session.id !== sender)
            .map((session) => session.agent),
        ),
      ]
      return yield* new UnknownTarget({
        message: `No session or agent "${to}". Known agents: ${known.join(", ") || "(none)"}`,
      })
    }
    return candidates[0]
  })

export const send = (
  sessions: Session.Interface,
  input: SendInput,
): Effect.Effect<DeliveryResult, UnknownTarget | SelfSend | TooLarge | RateLimited> =>
  Effect.gen(function* () {
    if (new TextEncoder().encode(input.text).byteLength > MAX_TEXT_BYTES)
      return yield* new TooLarge({ message: `text exceeds ${MAX_TEXT_BYTES} bytes` })
    if (input.to === input.sender.sessionID)
      return yield* new SelfSend({ message: "cannot message own session" })

    const target = yield* resolveTarget(sessions, input.to, input.sender.sessionID)
    const pair = `${input.sender.sessionID}->${target.id}`
    const now = Date.now()
    const hits = (windows.get(pair) ?? []).filter((time) => now - time < RATE_WINDOW_MS)
    if (hits.length >= RATE_LIMIT) return yield* new RateLimited({ message: `Rate limit exceeded for ${pair}` })
    hits.push(now)
    windows.set(pair, hits)

    const busy = (yield* sessions.active).has(target.id)
    const admitted = yield* sessions
      .synthetic({
        sessionID: target.id,
        text: `[agent-message from=${input.sender.agent} session=${input.sender.sessionID}]\n${input.text}`,
        description: `Agent message from ${input.sender.agent}`,
        metadata: {
          source: "agent-message",
          sender: { sessionID: input.sender.sessionID, agent: input.sender.agent },
          to: target.id,
          ...(input.replyTo === undefined ? {} : { replyTo: input.replyTo }),
          ...(input.urgent === undefined ? {} : { urgent: input.urgent }),
        },
        delivery: busy && !input.urgent ? "queue" : "steer",
        resume: true,
      })
      .pipe(
        Effect.catchTag("Session.NotFoundError", () =>
          Effect.fail(new UnknownTarget({ message: `No session ${target.id}` })),
        ),
        Effect.catchTag("Session.SyntheticConflictError", (error) =>
          Effect.fail(new UnknownTarget({ message: `Conflicting agent message ${error.inputID}` })),
        ),
      )

    return {
      target: target.id,
      delivery: admitted.delivery === "steer" ? ("delivered" as const) : ("queued" as const),
    }
  })

export const lookup = (
  sessions: Session.Interface,
  query: RegistryQuery = {},
): Effect.Effect<ReadonlyArray<RegistryEntry>> =>
  Effect.gen(function* () {
    const all = (yield* sessions.list().pipe(Effect.orDie)).data
    const active = yield* sessions.active
    return all
      .filter((session): session is Session.Info & { agent: Agent.ID } => session.agent !== undefined)
      .filter((session) => session.time.archived === undefined)
      .filter((session) => query.agent === undefined || session.agent === Agent.ID.make(query.agent))
      .filter((session) => query.directory === undefined || session.location.directory === query.directory)
      .map((session) => ({
        sessionID: session.id,
        agent: session.agent,
        directory: session.location.directory,
        ...(session.title === undefined ? {} : { title: session.title }),
        status: active.has(session.id) ? ("busy" as const) : ("idle" as const),
        lastActive: DateTime.toEpochMillis(session.time.updated),
      }))
      .filter((entry) => query.status === undefined || entry.status === query.status)
      .sort((a, b) => b.lastActive - a.lastActive)
  })
