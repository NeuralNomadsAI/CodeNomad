# Subagent depth

- Blood `str` is UTF-8, so a lone surrogate escape reads as U+FFFD and changes the document's expectation hash and rewritten string: `{"a":"\ud800"}`.
- A PUT body with a repeated key is refused; the reference keeps the last: `std.json.Value.parse("{\"a\":1,\"a\":2}")` keeps both members.
