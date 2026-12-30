export * as SessionSidechat from "./sidechat.js"

import type { SessionSchema } from "./schema.js"

/**
 * Side chats are child sessions shown under their main chat, but they are not subagents: they do
 * not report a background result to their parent, and their model request includes the parent's
 * conversation as context.
 */
export const METADATA_KEY = "sidechat"

export const isSidechat = (session: { readonly metadata?: SessionSchema.Metadata } | undefined) =>
  session?.metadata?.[METADATA_KEY] === true
