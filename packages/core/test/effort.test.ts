import { expect, test } from "bun:test"
import { Model } from "@opencode/core/model"
import { SwitcherEffortPlugin } from "@opencode/core/plugin/effort"

const advertised: SwitcherEffortPlugin.Advertised = {
  parameter: "chat_template_kwargs.reasoning_effort",
  types: ["string", "integer"],
  string_values: ["low", "medium", "high", "max"],
  integer: { min: 50, max: 100 },
  default: "high",
  aliases: { medium: 62 },
}

test("derives the model switcher inventory URL from a model endpoint", () => {
  expect(SwitcherEffortPlugin.switcherURL("http://100.126.102.37:8000/v1")).toBe(
    "http://100.126.102.37:9000/v1/list",
  )
  expect(SwitcherEffortPlugin.switcherURL("not a url")).toBeUndefined()
})

test("nests the advertised parameter", () => {
  expect(SwitcherEffortPlugin.nestedParameter("chat_template_kwargs.reasoning_effort", 62)).toEqual({
    chat_template_kwargs: { reasoning_effort: 62 },
  })
  expect(SwitcherEffortPlugin.nestedParameter("reasoning_effort", "high")).toEqual({ reasoning_effort: "high" })
})

test("offers named variants and every integer in the advertised range", () => {
  const variants = SwitcherEffortPlugin.variants(advertised)
  const ids = variants.map((variant) => String(variant.id))
  expect(ids.slice(0, 4)).toEqual(["low", "medium", "high", "max"])
  expect(ids).toContain("50")
  expect(ids).toContain("62")
  expect(ids).toContain("100")
  expect(ids).toHaveLength(4 + 51)
  expect(variants.find((variant) => String(variant.id) === "medium")?.body).toEqual({
    chat_template_kwargs: { reasoning_effort: 62 },
  })
  expect(variants.find((variant) => String(variant.id) === "62")?.body).toEqual({
    chat_template_kwargs: { reasoning_effort: 62 },
  })
  expect(variants.find((variant) => String(variant.id) === "max")?.body).toEqual({
    chat_template_kwargs: { reasoning_effort: "max" },
  })
})

test("describes the effort control for clients", () => {
  expect(SwitcherEffortPlugin.effort(advertised)).toEqual({
    values: ["low", "medium", "high", "max"],
    integer: { min: 50, max: 100 },
    default: "high",
    aliases: { medium: 62 },
  })
})

test("ignores a switcher without effort metadata", () => {
  expect(SwitcherEffortPlugin.effort({})).toBeUndefined()
  expect(SwitcherEffortPlugin.variants({ string_values: ["low"] }).map((variant) => String(variant.id))).toEqual(["low"])
})

test("preserves variants from other plugins while replacing effort ids", () => {
  const existing = [
    { id: Model.VariantID.make("low"), headers: {}, body: { stale: true } },
    {
      id: Model.VariantID.make("non-thinking"),
      headers: {},
      body: { chat_template_kwargs: { thinking_mode: "chat" } },
    },
  ]
  const generated = SwitcherEffortPlugin.variants({
    parameter: "chat_template_kwargs.reasoning_effort",
    string_values: ["low", "high"],
  })

  const merged = SwitcherEffortPlugin.mergeVariants(generated, existing)

  expect(merged.map((variant) => String(variant.id))).toEqual(["low", "high", "non-thinking"])
  expect(merged.find((variant) => String(variant.id) === "low")?.body).toEqual({
    chat_template_kwargs: { reasoning_effort: "low" },
  })
  expect(merged.find((variant) => String(variant.id) === "non-thinking")?.body).toEqual({
    chat_template_kwargs: { thinking_mode: "chat" },
  })
})
