export * as Observability from "./observability.js"

import { filesystem } from "./effect/app-node-platform.js"
import { LayerNode } from "./effect/layer-node.js"
import { Layer, Logger, References } from "effect"
import { Logging } from "./observability/logging.js"

export interface Options {
  readonly channel?: string
}

export function layer(options: Options = {}) {
  const channel = options.channel ?? "local"
  return Logger.layer(Logging.loggers(channel === "local", channel), { mergeWithExisting: false }).pipe(
    Layer.provide(LayerNode.compile(filesystem)),
    Layer.orDie,
    Layer.merge(Layer.succeed(References.MinimumLogLevel, Logging.minimumLogLevel())),
  )
}

// Layer.suspend: constructing the loggers eagerly at module scope performs
// I/O (file logger, run id) that workerd forbids in global scope.
export const node = LayerNode.make({
  name: "observability",
  layer: Layer.suspend(() => layer()),
  deps: [],
})
