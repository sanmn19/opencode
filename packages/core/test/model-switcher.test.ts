import { expect, test } from "bun:test"
import { Provider } from "@opencode/core/provider"
import { ModelSwitcherPlugin, type SwitcherListing } from "@opencode/core/plugin/model-switcher"

const providerID = Provider.ID.make("vllm")

const listing: SwitcherListing = {
  models: [
    {
      name: "ds41-flare",
      label: "DeepSeek-V4.1-Flash-1214",
      served_model_name: "DeepSeek-V4.1-Flash",
      active: true,
      enabled: true,
      capabilities: ["tools", "reasoning"],
      inputs: ["text", "image"],
      outputs: ["text"],
      sampling: {
        context_window: 1048576,
        recommended_max_output_tokens: 262144,
        default_mode: "thinking",
        modes: {
          thinking: { parameters: { temperature: 1, top_p: 1, top_k: -1 } },
          "non-thinking": {
            parameters: { temperature: 1, top_p: 1 },
            request_overrides: { chat_template_kwargs: { thinking_mode: "chat" } },
          },
        },
      },
      reasoning_effort: {
        parameter: "chat_template_kwargs.reasoning_effort",
        default: "high",
        string_values: ["low", "high"],
        integer: { min: 50, max: 100 },
      },
    },
  ],
}

test("builds the switcher models with sampling defaults, modes, limits, and active alias", () => {
  const models = ModelSwitcherPlugin.buildModels(providerID, listing)

  expect(models.map((model) => String(model.id))).toEqual(["ds41-flare", "DeepSeek-V4.1-Flash"])
  const main = models[0]!
  expect(String(main.modelID)).toBe("DeepSeek-V4.1-Flash")
  expect(main.name).toContain("· active")
  expect(main.body).toEqual({
    temperature: 1,
    top_p: 1,
    top_k: -1,
    chat_template_kwargs: { reasoning_effort: "high" },
  })
  expect(main.variants.map((variant) => String(variant.id))).toEqual(["non-thinking"])
  expect(main.variants[0]!.body).toEqual({
    temperature: 1,
    top_p: 1,
    chat_template_kwargs: { thinking_mode: "chat" },
  })
  expect(main.limit).toEqual({ context: 1048576, output: 262144 })
  expect(main.compatibility?.reasoningField).toBe("reasoning_content")
  expect(main.capabilities.tools).toBe(true)
  expect(main.capabilities.input).toEqual(["text", "image"])
  expect(main.capabilities.temperature).toBe(true)

  const alias = models[1]!
  expect(String(alias.modelID)).toBe("DeepSeek-V4.1-Flash")
  expect(alias.name).toContain("(active API alias)")
})

test("falls back to the first mode when no default mode is advertised", () => {
  const model = {
    name: "plain",
    sampling: {
      modes: {
        thinking: { parameters: { temperature: 0.5 } },
        "non-thinking": { request_overrides: { chat_template_kwargs: { thinking_mode: "chat" } } },
      },
    },
  }

  expect(ModelSwitcherPlugin.defaultModeOf(model).name).toBe("thinking")
  expect(ModelSwitcherPlugin.modeVariants(model).map((variant) => String(variant.id))).toEqual(["non-thinking"])
})

test("caps the output limit at half the context window", () => {
  const model = {
    name: "small",
    sampling: { context_window: 32768, recommended_max_output_tokens: 32000 },
  }

  const built = ModelSwitcherPlugin.buildModel(providerID, model)!
  expect(built.limit).toEqual({ context: 32768, output: 16384 })
})
