# Subagent depth

- Routes are not mounted: there is no HTTP core yet. `cn.server.subagent_depth.get`/`put` take the raw query and body over the `Host` service, which nothing provides; Fastify's content-type and JSON body refusals belong to the HTTP layer.
- Blood `str` is UTF-8, so a lone surrogate escape reads as U+FFFD and changes the document's expectation hash and rewritten string: `{"a":"\ud800"}`.
- A PUT body with a repeated key is refused; the reference keeps the last: `std.json.Value.parse("{\"a\":1,\"a\":2}")` keeps both members.
