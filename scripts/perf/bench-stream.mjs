export const words = ["alpha beta gamma delta epsilon", "render store event frame patch", "eta theta iota kappa lambda"]

export function liveChunk(i, code, pass) {
  let text = (i % 40 === 0 ? `\n\n### Part ${i / 40}\n\n` : " ") + words[i % words.length]
  if (i % 60 === 30) text += `\n\n\`\`\`ts\nfunction f${i}() { return ${i} }\n\`\`\`\n\n`
  const marker = i % 8 === 0 ? `MK${code}${pass.padStart(2, "0")}${String(i).padStart(4, "0")}K` : undefined
  return { marker, content: marker ? `${text} ${marker} ` : text }
}
