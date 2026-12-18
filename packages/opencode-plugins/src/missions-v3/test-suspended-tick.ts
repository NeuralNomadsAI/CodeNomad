export const brief = { title: "Check", objective: "Verify" }
export const daily = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }
export const once = { ...daily, id: "once", kind: "prompt", prompt: "Check the release", trigger: { type: "at", at: "in 1 minute" } }
