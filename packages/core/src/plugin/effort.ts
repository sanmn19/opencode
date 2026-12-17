export * as SwitcherEffortPlugin from "./effort"

import { define } from "@opencode/plugin/effect/plugin"
import { Effect } from "effect"
import { HttpClient } from "effect/http"
import { Config } from "../config.js"
import { Model } from "../model.js"

/**
 * One entry of a model switcher's `GET /v1/list` response describing the reasoning effort its upstream model accepts.
 * Names and integers can be advertised together; `aliases` maps a name to the integer it stands for.
 */
export type Advertised = {
  readonly parameter?: string
  readonly types?: readonly string[]
  readonly string_values?: readonly string[]
  readonly integer?: { readonly min?: number; readonly max?: number }
  readonly default?: string
  readonly aliases?: Readonly<Record<string, number>>
}

export type Listing = {
  readonly models?: readonly {
    readonly served_model_name?: string
    readonly enabled?: boolean
    readonly reasoning_effort?: Advertised | null
  }[]
}

/** Effort is sent at the top level unless the switcher names a different request parameter. */
export const DEFAULT_PARAMETER = "reasoning_effort"

/** The switcher exposing a model's inventory listens on the same host as the model endpoint, one port up. */
export function switcherURL(baseURL: string): string | undefined {
  try {
    const url = new URL(baseURL)
    url.port = "9000"
    url.pathname = "/v1/list"
    url.search = ""
    url.hash = ""
    return url.toString()
  } catch {
    return undefined
  }
}

function hostname(baseURL: string): string | undefined {
  try {
    return new URL(baseURL).hostname
  } catch {
    return undefined
  }
}

/** `chat_template_kwargs.reasoning_effort` becomes `{ chat_template_kwargs: { reasoning_effort: value } }`. */
export function nestedParameter(parameter: string, value: string | number): Record<string, unknown> {
  const parts = parameter.split(".").filter(Boolean)
  let result: unknown = value
  for (let index = parts.length - 1; index >= 0; index--) result = { [parts[index]!]: result }
  return result as Record<string, unknown>
}

/**
 * Variants carrying each advertised effort. Named values stay strings unless the switcher aliases them to an
 * integer, and every integer in the range gets its own numeric variant id so clients can drive a slider.
 */
export function variants(advertised: Advertised): Model.Info["variants"] {
  const parameter = advertised.parameter || DEFAULT_PARAMETER
  const aliases = advertised.aliases ?? {}
  const result: Model.Info["variants"][number][] = []
  const seen = new Set<string>()
  for (const value of advertised.string_values ?? []) {
    if (seen.has(value)) continue
    seen.add(value)
    result.push({
      id: Model.VariantID.make(value),
      headers: {},
      body: nestedParameter(parameter, aliases[value] ?? value),
    })
  }
  const min = advertised.integer?.min
  const max = advertised.integer?.max
  if (
    typeof min === "number" &&
    typeof max === "number" &&
    Number.isInteger(min) &&
    Number.isInteger(max) &&
    min <= max &&
    max - min <= 1000
  ) {
    for (let value = min; value <= max; value++) {
      const id = String(value)
      if (seen.has(id)) continue
      seen.add(id)
      result.push({ id: Model.VariantID.make(id), headers: {}, body: nestedParameter(parameter, value) })
    }
  }
  return result
}

/** The client-facing control descriptor; absent when the switcher advertises neither names nor a range. */
/** Effort variants win on id collisions; variants added by other plugins (sampling modes) stay. */
export function mergeVariants(
  generated: Model.Info["variants"],
  existing: Model.Info["variants"],
): Model.MutableInfo["variants"] {
  const ids = new Set(generated.map((variant) => String(variant.id)))
  return [
    ...generated.map((variant) => ({ ...variant })),
    ...existing.filter((variant) => !ids.has(String(variant.id))),
  ]
}

export type EffortControl = {
  values?: string[]
  integer?: { min: number; max: number }
  default?: string
  aliases?: Record<string, number>
}

export function effort(advertised: Advertised): EffortControl | undefined {
  const values: string[] | undefined = advertised.string_values?.length ? [...advertised.string_values] : undefined
  const min = advertised.integer?.min
  const max = advertised.integer?.max
  const integer =
    typeof min === "number" && typeof max === "number" && Number.isInteger(min) && Number.isInteger(max) && min <= max
      ? { min, max }
      : undefined
  if (!values && !integer) return undefined
  const aliases: Record<string, number> | undefined =
    advertised.aliases && Object.keys(advertised.aliases).length > 0 ? { ...advertised.aliases } : undefined
  return {
    ...(values === undefined ? {} : { values }),
    ...(integer === undefined ? {} : { integer }),
    ...(advertised.default === undefined ? {} : { default: advertised.default }),
    ...(aliases === undefined ? {} : { aliases }),
  }
}

export const Plugin = define({
  id: "opencode.switcher.effort",
  effect: Effect.fn(function* (ctx) {
    const config = yield* Config.Service
    const http = HttpClient.filterStatusOk(yield* HttpClient.HttpClient)

    const urls = new Set<string>()
    const explicit = process.env.OPENCODE_MODEL_SWITCHER_URL
    if (explicit) urls.add(explicit)
    for (const entry of yield* config.entries()) {
      if (entry.type !== "document") continue
      for (const provider of Object.values(entry.info.providers ?? {})) {
        const baseURL = (provider.settings as Record<string, unknown> | undefined)?.baseURL
        if (typeof baseURL !== "string") continue
        const url = switcherURL(baseURL)
        if (url) urls.add(url)
      }
    }
    if (urls.size === 0) return

    const byHost = new Map<string, Advertised>()
    const byName = new Map<string, Advertised>()
    yield* Effect.forEach(
      urls,
      (url) =>
        http.get(url).pipe(
          Effect.flatMap((response) => response.json),
          Effect.map((body) => {
            const host = hostname(url) ?? ""
            for (const item of (body as Listing).models ?? []) {
              if (!item.reasoning_effort || item.enabled === false || !item.served_model_name) continue
              byHost.set(`${host}|${item.served_model_name}`, item.reasoning_effort)
              byName.set(item.served_model_name, item.reasoning_effort)
            }
          }),
          Effect.catch(() => Effect.void),
        ),
      { concurrency: "unbounded" },
    )
    if (byName.size === 0) return

    yield* ctx.model.transform((models) => {
      for (const model of models.list()) {
        const provider = models.provider.get(model.providerID)?.provider
        const baseURL =
          (typeof model.settings?.baseURL === "string" ? model.settings.baseURL : undefined) ??
          (typeof provider?.settings?.baseURL === "string" ? provider.settings.baseURL : undefined)
        const host = baseURL === undefined ? undefined : hostname(baseURL)
        const name = model.modelID ?? model.id
        const advertised = (host === undefined ? undefined : byHost.get(`${host}|${name}`)) ?? byName.get(name)
        if (!advertised) continue
        const next = variants(advertised)
        if (next.length === 0) continue
        models.update(model.providerID, model.id, (draft) => {
          draft.variants = mergeVariants(next, draft.variants)
          draft.effort = effort(advertised)
        })
      }
    })
  }),
})
