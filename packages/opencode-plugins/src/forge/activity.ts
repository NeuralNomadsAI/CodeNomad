import { Schema, SchemaTransformation } from "effect"
import { contractSchema, isoDateTimeOffset, positiveInt, strRange, type ContractOutput } from "../schema-contract"
import { forgeWebUrl } from "./open-repository"
import type { ForgeResponse } from "./transport"

export interface ForgeActivityCondition {
  readonly provider: "github" | "gitlab" | "gitea"
  readonly host: string
  readonly repository: string
  readonly event: "issue-created" | "pull-request-opened" | "pull-request-merged"
  readonly author?: string
}

function truncateText(value: string, max: number): string {
  const trimmed = value.trim()
  return trimmed.length <= max ? trimmed : `${trimmed.slice(0, Math.max(1, max - 1)).trimEnd()}…`
}

export const ACTIVITY_PAGE_SIZE = 50
const timestamp = isoDateTimeOffset.pipe(Schema.decodeTo(Schema.String, SchemaTransformation.transform({
  decode: value => new Date(value).toISOString(),
  encode: value => value,
})))
const timestampSchema = contractSchema(timestamp)
const common = {
  title: strRange(1, 4096).pipe(Schema.decodeTo(Schema.String, SchemaTransformation.transform({
    decode: value => truncateText(value, 240),
    encode: value => value,
  }))),
  created_at: timestamp,
  updated_at: timestamp,
}
const user = Schema.NullOr(Schema.Struct({ login: strRange(1, 100) }))
const apiOptions = { onExcessProperty: "ignore" } as const
const valuesSchema = contractSchema(Schema.Array(Schema.Unknown).check(Schema.isMaxLength(ACTIVITY_PAGE_SIZE)), apiOptions)
const github = contractSchema(Schema.Struct({
  ...common, number: positiveInt, html_url: Schema.String, user,
  pull_request: Schema.optional(Schema.Struct({ merged_at: Schema.optional(Schema.NullOr(timestamp)) })),
}), apiOptions)
const gitlab = contractSchema(Schema.Struct({
  ...common, iid: positiveInt, web_url: Schema.String,
  author: Schema.NullOr(Schema.Struct({ username: strRange(1, 100) })),
  merged_at: Schema.optional(Schema.NullOr(timestamp)),
}), apiOptions)
const gitea = contractSchema(Schema.Struct({
  ...common, number: positiveInt, html_url: Schema.String, user,
  pull_request: Schema.optional(Schema.Unknown), merged: Schema.optional(Schema.Boolean),
  merged_at: Schema.optional(Schema.NullOr(timestamp)),
}), apiOptions)

/** Activity queries include closed work and retain timestamps; Contribute's open-item pages remain independent. */
export function forgeActivityPath(condition: ForgeActivityCondition, page: number, since?: string) {
  const { provider, repository, event } = condition, issue = event === "issue-created"
  const query = new URLSearchParams({ page: String(page), state: "all" })
  let endpoint: string
  if (provider === "github") {
    endpoint = `repos/${repository}/issues`
    query.set("per_page", String(ACTIVITY_PAGE_SIZE)); query.set("sort", "updated"); query.set("direction", "desc")
    if (since) query.set("since", since)
    if (condition.author) query.set("creator", condition.author)
  } else if (provider === "gitlab") {
    endpoint = `projects/${encodeURIComponent(repository)}/${issue ? "issues" : "merge_requests"}`
    const merged = event === "pull-request-merged"
    query.set("scope", "all"); query.set("per_page", String(ACTIVITY_PAGE_SIZE)); query.set("order_by", merged ? "merged_at" : "updated_at"); query.set("sort", "desc")
    if (merged) query.set("state", "merged")
    if (since) query.set(merged ? "merged_after" : "updated_after", since)
    if (condition.author) query.set("author_username", condition.author)
  } else {
    endpoint = `repos/${repository}/${issue ? "issues" : "pulls"}`
    query.set("limit", String(ACTIVITY_PAGE_SIZE))
    if (issue) { query.set("type", "issues"); if (since) query.set("since", since); if (condition.author) query.set("created_by", condition.author) }
    else query.set("sort", "recentupdate")
  }
  return `${endpoint}?${query}`
}

export function forgeActivityPage(response: ForgeResponse, condition: ForgeActivityCondition, seen = 0) {
  const { provider, event, repository, host } = condition, issue = event === "issue-created"
  const values = valuesSchema.parse(JSON.parse(response.body))
  const rows = values.map(value => {
    const item = provider === "github" ? github.parse(value) : provider === "gitlab" ? gitlab.parse(value) : gitea.parse(value)
    const number = "iid" in item ? item.iid : item.number
    const pull = provider === "github" || provider === "gitea" && issue ? !!("pull_request" in item && item.pull_request) : !issue
    const mergedAt = provider === "github" ? (item as ContractOutput<typeof github>).pull_request?.merged_at : (item as ContractOutput<typeof gitlab>).merged_at
    const author = "author" in item ? item.author?.username : "user" in item ? item.user?.login : undefined
    const url = "web_url" in item ? item.web_url : item.html_url
    if (url.toLowerCase() !== forgeWebUrl(provider, host, repository, pull ? "pullRequest" : "issue", number).toLowerCase())
      throw new Error("Foreign forge activity URL")
    const at = event === "pull-request-merged" ? mergedAt : item.created_at
    // GitLab updates and merges have independent clocks; coverage follows the requested ordering field.
    const orderAt = provider === "gitlab" && event === "pull-request-merged" ? timestampSchema.parse(mergedAt) : item.updated_at
    return { id: String(number), at: at ?? item.created_at, orderAt, repository, title: item.title, url,
      ...(author ? { author } : {}), matches: (issue !== pull) && (event !== "pull-request-merged" || !!mergedAt)
        && (!condition.author || author?.toLowerCase() === condition.author) }
  })
  const link = response.headers.get("link"), next = response.headers.get("x-next-page")
  const total = response.headers.get("x-total") ?? response.headers.get("x-total-count")
  if (total !== undefined && (!/^\d+$/.test(total) || !Number.isSafeInteger(Number(total)))) throw new Error("Invalid forge activity total")
  // Empty or contradictory pagination is refused by the caller; never follow a forge-supplied URL.
  const more = next !== undefined ? !!next : link !== undefined ? /rel="?next"?/.test(link)
    : total !== undefined ? Number(total) > seen + values.length : values.length === ACTIVITY_PAGE_SIZE
  return { rows, more, ordered: provider !== "gitea" || !issue }
}
