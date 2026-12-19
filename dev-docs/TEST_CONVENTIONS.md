# Test conventions

For asynchronous changes, start with the [transition map](TRANSITIONS.md). When the owner, decision or regression fixture changes, update the relevant guide and its pointers in the same change.

Before adding a new qualification driver, browser probe or standalone test harness, read the documents that record the project's test methods — [`scripts/rune/QUALIFICATION.md`](../scripts/rune/QUALIFICATION.md), [`scripts/rune/web-README.md`](../scripts/rune/web-README.md) and [Contributing](../CONTRIBUTING.md) — and reuse an established method when it fits. Introduce new test infrastructure only when the existing methods do not cover the case.

Document new drivers, probes and standalone test harnesses in those method documents in the same change so contributors and agents can discover and reuse them.
