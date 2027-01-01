# push

- No alert is sent: nothing feeds `Waiting` or direct messages to the area. Unblocked by the OpenCode event bridge, which provides `Conversations` and `Relevance`.
- Changing the server password keeps this computer's subscriptions. Unblocked by `auth`'s `set_password` calling `state.revoke(.Local)`.
- Alerts are sent one after another, not four at once. Unblocked by the worker that runs them.
