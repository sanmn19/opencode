export * as AgentMessageTool from "./agent-message.js"

import { ToolFailure } from "@opencode/ai/effect"
import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect, Schema } from "effect"
import { AgentMail } from "../../agent-mail.js"
import { Session } from "../../session.js"
import { SessionMessage } from "../../session/message.js"

export const name = "agent_message"

export const Input = Schema.Struct({
  to: Schema.String.annotate({ description: "Recipient: a session ID or an agent name" }),
  text: Schema.String.annotate({ description: "Message body (text only)" }),
  replyTo: Schema.optionalKey(Schema.String).annotate({
    description: "Message ID this message replies to",
  }),
  urgent: Schema.optionalKey(Schema.Boolean).annotate({
    description: "Process at the recipient's next step boundary even while busy",
  }),
})

export const Output = Schema.String

export const description = [
  "Send a message to another agent's session — a peer agent you're coordinating with, or your parent agent.",
  "Delivery: if the recipient is idle it wakes and processes the message; if it is busy, the message is queued and delivered when it next becomes idle.",
  "Use urgent to steer a busy recipient at its next step boundary instead of waiting.",
  "Not sure who to message? Call agent_lookup first to discover available agents and their status.",
].join("\n")

export const Plugin = {
  id: "opencode.tool.agent-message",
  effect: Effect.fn("AgentMessageTool.Plugin")(function* (ctx: Context) {
    const sessions = yield* Session.Service

    yield* ctx.tool
      .transform((editor) =>
        editor.add({
          name,
          options: { codemode: false },
          description,
          input: Input,
          output: Output,
          execute: (input, context) =>
            AgentMail.send(sessions, {
                to: input.to,
                text: input.text,
                urgent: input.urgent,
                replyTo: input.replyTo === undefined ? undefined : SessionMessage.ID.make(input.replyTo),
                sender: { sessionID: context.sessionID, agent: context.agent },
              })
              .pipe(
                Effect.map((result) => ({
                  output:
                    result.delivery === "delivered"
                      ? `Delivered to session ${result.target}. It will be processed at the recipient's next safe boundary.`
                      : `Queued for session ${result.target}; delivered when it next becomes idle.`,
                })),
                Effect.mapError(
                  (error) => new ToolFailure({ message: error.message, error }),
                ),
              ),
        }),
      )
      .pipe(Effect.orDie)
  }),
}
