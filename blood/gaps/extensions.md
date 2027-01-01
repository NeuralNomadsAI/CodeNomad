# Panel extensions: what is missing

- `images.*`, `composer.references` and `conversation.*` calls answer 503: they need the conversation history of the sessions area.
- Installed panels do not yet follow their integration's updates (`follow_wanted`, `may_follow` have no caller): the integrations status route starts that.
- Snapshots that plugins publish as OpenCode events are not read (`PluginDataStore.ingest` has no caller); `PUT /data` works.
- OpenCode agent and skill files are published into the connected OpenCode's global folder (`publish`). The connection is watched once a second; the test benches' folder confinement is not ported.
- The follow-up queue merge of the reference is not ported.
- The script store is reparsed at each read; the reference caches it.
