export * as AgentLookupTool from "./agent-lookup.js"

import type { Context } from "@opencode/plugin/effect/plugin"
import { Effect, Schema } from "effect"
import { AgentMail } from "../../agent-mail.js"
import { Session } from "../../session.js"

export const name = "agent_lookup"

export const Input = Schema.Struct({
  name: Schema.optionalKey(Schema.String).annotate({ description: "Filter by agent name (exact match)" }),
  directory: Schema.optionalKey(Schema.String).annotate({ description: "Filter by project directory (exact match)" }),
  status: Schema.optionalKey(Schema.Literals(["busy", "idle"])).annotate({
    description: "Filter by current status",
  }),
})

export const Output = Schema.String

export const description = [
  "Discover other agent sessions in this instance that you can message with agent_message.",
  "Use this BEFORE agent_message whenever you don't know the exact agent name or session ID,",
  "or when you want to check whether a peer is busy or idle before messaging it.",
].join("\n")

export const Plugin = {
  id: "opencode.tool.agent-lookup",
  effect: Effect.fn("AgentLookupTool.Plugin")(function* (ctx: Context) {
    const sessions = yield* Session.Service

    yield* ctx.tool
      .transform((editor) =>
        editor.add({
          name,
          options: { codemode: false },
          description,
          input: Input,
          output: Output,
          execute: (input) =>
            AgentMail.lookup(sessions, { agent: input.name, directory: input.directory, status: input.status }).pipe(
              Effect.map((entries) => ({
                output:
                  entries.length === 0
                    ? "No matching agent sessions found."
                    : entries
                        .map((entry) =>
                          [
                            `- ${entry.agent} (${entry.status})`,
                            `  session: ${entry.sessionID}`,
                            `  directory: ${entry.directory}`,
                            ...(entry.title === undefined ? [] : [`  title: ${entry.title}`]),
                          ].join("\n"),
                        )
                        .join("\n"),
              })),
            ),
        }),
      )
      .pipe(Effect.orDie)
  }),
}
