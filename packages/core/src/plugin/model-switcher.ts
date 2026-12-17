export * as ModelSwitcherPlugin from "./model-switcher"

import { define } from "@opencode/plugin/effect/plugin"
import { Effect } from "effect"
import { Config } from "../config.js"
import { Model } from "../model.js"
import { Provider } from "../provider.js"
import { DEFAULT_PARAMETER, switcherURL, type Advertised } from "./effort.js"

/**
 * One model in a model switcher's `GET /v1/list` response. The switcher publishes the sampling defaults,
 * modes, limits, and capabilities its upstream model was launched with.
 */
export type SwitcherMode = {
  readonly label?: string
  readonly parameters?: Readonly<Record<string, unknown>>
  readonly request_overrides?: Readonly<Record<string, unknown>>
}

export type SwitcherModel = {
  readonly name?: string
  readonly label?: string
  readonly served_model_name?: string
  readonly enabled?: boolean
  readonly active?: boolean
  readonly capabilities?: readonly string[]
  readonly inputs?: readonly string[]
  readonly outputs?: readonly string[]
  readonly sampling?: {
    readonly context_window?: number
    readonly max_output_tokens?: number
    readonly recommended_max_output_tokens?: number
    readonly default_mode?: string
    readonly modes?: Readonly<Record<string, SwitcherMode>>
  }
  readonly reasoning_effort?: Advertised | null
}

export type SwitcherListing = {
  readonly models?: readonly SwitcherModel[]
  readonly active?: string | null
}

const SWITCHER_PACKAGE = "@opencode/ai/providers/openai-compatible"

function deepMerge(target: Record<string, unknown>, source: Readonly<Record<string, unknown>> | undefined) {
  if (!source || typeof source !== "object") return target
  for (const [key, value] of Object.entries(source)) {
    if (value && typeof value === "object" && !Array.isArray(value)) {
      const current = target[key]
      const next =
        current && typeof current === "object" && !Array.isArray(current) ? (current as Record<string, unknown>) : {}
      target[key] = deepMerge({ ...next }, value as Record<string, unknown>)
    } else {
      target[key] = value
    }
  }
  return target
}

function setPath(target: Record<string, unknown>, path: string, value: unknown) {
  const parts = path.split(".").filter(Boolean)
  if (parts.length === 0) return target
  let current: Record<string, unknown> = target
  for (let index = 0; index < parts.length - 1; index++) {
    const key = parts[index]!
    const next = current[key]
    if (!next || typeof next !== "object" || Array.isArray(next)) current[key] = {}
    current = current[key] as Record<string, unknown>
  }
  current[parts[parts.length - 1]!] = value
  return target
}

function modeBody(mode: SwitcherMode | undefined) {
  const body: Record<string, unknown> = {}
  if (mode?.parameters && typeof mode.parameters === "object") Object.assign(body, mode.parameters)
  if (mode?.request_overrides && typeof mode.request_overrides === "object")
    deepMerge(body, mode.request_overrides)
  return body
}

export function defaultModeOf(model: SwitcherModel) {
  const sampling = model.sampling ?? {}
  const modes = sampling.modes ?? {}
  if (sampling.default_mode && modes[sampling.default_mode])
    return { name: sampling.default_mode, mode: modes[sampling.default_mode]!, modes }
  const first = Object.keys(modes)[0]
  return first ? { name: first, mode: modes[first]!, modes } : { name: "default", mode: undefined, modes }
}

/** Sampling body for the default mode, including the default reasoning effort. */
export function defaultBody(model: SwitcherModel) {
  const { mode } = defaultModeOf(model)
  const body = modeBody(mode)
  const effort = model.reasoning_effort
  if (effort?.default !== undefined) setPath(body, effort.parameter || DEFAULT_PARAMETER, effort.default)
  return body
}

/** Non-default sampling modes (for example non-thinking) as request-body variants. */
export function modeVariants(model: SwitcherModel): Model.MutableInfo["variants"] {
  const { name: defaultName, modes } = defaultModeOf(model)
  const result: Model.MutableInfo["variants"][number][] = []
  for (const [name, mode] of Object.entries(modes)) {
    if (name === defaultName) continue
    result.push({ id: Model.VariantID.make(name), headers: {}, body: modeBody(mode) })
  }
  return result
}

export function buildModel(providerID: Provider.ID, model: SwitcherModel): Model.Info | undefined {
  const name = model.name ? String(model.name) : undefined
  if (!name) return undefined
  const served = String(model.served_model_name || name)
  const sampling = model.sampling ?? {}
  const { mode } = defaultModeOf(model)
  const params = mode?.parameters && typeof mode.parameters === "object" ? mode.parameters : {}
  const context =
    Number.isFinite(Number(sampling.context_window)) && Number(sampling.context_window) > 0
      ? Number(sampling.context_window)
      : 200000
  const recommended = Number(sampling.recommended_max_output_tokens ?? sampling.max_output_tokens)
  const output =
    Number.isFinite(recommended) && recommended > 0
      ? Math.max(1024, Math.min(Math.floor(recommended), Math.floor(context / 2)))
      : 32000
  const capabilities = Array.isArray(model.capabilities) ? model.capabilities : []
  const inputs = Array.isArray(model.inputs) && model.inputs.length ? model.inputs : ["text"]
  const outputs = Array.isArray(model.outputs) && model.outputs.length ? model.outputs : ["text"]
  const id = Model.ID.make(name)
  const base: Model.Info = Model.Info.default(providerID, id)
  return {
    ...base,
    id,
    modelID: Model.ID.make(served),
    name: String(model.label || name) + (model.active ? " · active" : ""),
    compatibility: {
      ...base.compatibility,
      ...(capabilities.includes("reasoning") ? { reasoningField: "reasoning_content" } : {}),
    },
    capabilities: {
      ...base.capabilities,
      tools: capabilities.includes("tools"),
      input: [...inputs],
      output: [...outputs],
      temperature: Object.prototype.hasOwnProperty.call(params, "temperature"),
    },
    body: defaultBody(model),
    variants: modeVariants(model),
    limit: { context, output },
    status: "active",
    enabled: model.enabled !== false,
  }
}

/** Every enabled switcher model, plus an alias under the active model's served API name. */
export function buildModels(providerID: Provider.ID, listing: SwitcherListing): Model.Info[] {
  const models = (listing.models ?? [])
    .filter((model) => model && model.name && (model.served_model_name || model.name))
    .map((model) => buildModel(providerID, model))
    .filter((model): model is Model.Info => model !== undefined)
  const active = (listing.models ?? []).find((model) => model.active && model.enabled !== false)
  if (active?.served_model_name && String(active.served_model_name) !== String(active.name)) {
    const alias = buildModel(providerID, active)
    if (alias) {
      models.push({
        ...alias,
        id: Model.ID.make(String(active.served_model_name)),
        name: `${active.label || active.name} (active API alias)`,
      })
    }
  }
  return models
}

async function fetchListing(url: string): Promise<SwitcherListing | undefined> {
  try {
    const response = await fetch(url, { signal: AbortSignal.timeout(4000), headers: { accept: "application/json" } })
    if (!response.ok) return undefined
    return (await response.json()) as SwitcherListing
  } catch {
    return undefined
  }
}

type Candidate = {
  readonly providerID: Provider.ID
  readonly baseURL: string
  readonly name?: string
  readonly package?: string
  readonly url: string
}

export const Plugin = define({
  id: "opencode.switcher.models",
  effect: Effect.fn(function* (ctx) {
    const config = yield* Config.Service
    const candidates: Candidate[] = []
    for (const entry of yield* config.entries()) {
      if (entry.type !== "document") continue
      for (const [id, item] of Object.entries(entry.info.providers ?? {})) {
        // A provider with a static model list is hand-managed; switcher-owned providers declare only a baseURL.
        if (item.models && Object.keys(item.models).length > 0) continue
        const baseURL = (item.settings as Record<string, unknown> | undefined)?.baseURL
        if (typeof baseURL !== "string") continue
        const url = switcherURL(baseURL)
        if (!url) continue
        candidates.push({ providerID: Provider.ID.make(id), baseURL, name: item.name, package: item.package, url })
      }
    }
    if (candidates.length === 0) return

    const snapshots = new Map<string, { listing: SwitcherListing; key: string }>()
    yield* Effect.forEach(
      candidates,
      (candidate) =>
        Effect.promise(() => fetchListing(candidate.url)).pipe(
          Effect.map((listing) => {
            if (listing) snapshots.set(candidate.providerID, { listing, key: JSON.stringify(listing) })
          }),
        ),
      { discard: true },
    )
    if (snapshots.size === 0) return

    yield* ctx.provider.transform((providers) => {
      for (const candidate of candidates) {
        const snapshot = snapshots.get(candidate.providerID)
        if (!snapshot) continue
        const models = buildModels(candidate.providerID, snapshot.listing)
        if (!providers.get(candidate.providerID)) {
          providers.add({
            info: {
              ...Provider.Info.empty(candidate.providerID),
              name: candidate.name ?? candidate.providerID,
              activation: "enabled",
              package: candidate.package ?? SWITCHER_PACKAGE,
              settings: { baseURL: candidate.baseURL },
            },
            models,
          })
        } else {
          providers.update(candidate.providerID, (provider) => {
            provider.activation = "enabled"
            if (candidate.name) provider.name = candidate.name
            if (candidate.package) provider.package = candidate.package
            provider.settings = { ...(provider.settings ?? {}), baseURL: candidate.baseURL }
          })
          providers.models.set(candidate.providerID, models)
        }
      }
    })

    yield* ctx.model.transform((models) => {
      if (models.default.get() !== undefined) return
      for (const candidate of candidates) {
        const snapshot = snapshots.get(candidate.providerID)
        const active = snapshot?.listing.models?.find((model) => model.active && model.enabled !== false)
        if (active?.name) {
          models.default.set(candidate.providerID, String(active.name))
          return
        }
      }
    })

    const refresh = Effect.gen(function* () {
      let changed = false
      for (const candidate of candidates) {
        const listing = yield* Effect.promise(() => fetchListing(candidate.url))
        if (!listing) continue
        const key = JSON.stringify(listing)
        if (snapshots.get(candidate.providerID)?.key === key) continue
        snapshots.set(candidate.providerID, { listing, key })
        changed = true
      }
      if (!changed) return
      yield* ctx.provider.reload()
      yield* ctx.model.reload()
    })

    yield* Effect.forkScoped(
      Effect.forever(Effect.sleep("10 seconds").pipe(Effect.andThen(refresh.pipe(Effect.catch(() => Effect.void))))),
    )
  }),
})
