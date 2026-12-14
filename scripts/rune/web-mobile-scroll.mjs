export function movedTowardOlderHistory(before, after) {
  if (!before.length || !after.length) return false
  const prevByLabel = new Map(before)
  let shared = false
  for (const [label, top] of after) {
    const oldTop = prevByLabel.get(label)
    if (oldTop !== undefined) {
      shared = true
      if (top - oldTop >= 20) return true
    }
  }
  if (shared) return false
  const rowIndex = label => {
    const match = /^Mobile history row (\d+)$/.exec(label)
    return match ? Number(match[1]) : null
  }
  const beforeTop = rowIndex(before[0][0]), afterTop = rowIndex(after[0][0])
  return beforeTop !== null && afterTop !== null && afterTop < beforeTop
}
