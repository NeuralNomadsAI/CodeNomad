# Test conventions

Before designing tests or qualification tooling for a change, read the documents that record the project's test methods — [`scripts/rune/QUALIFICATION.md`](../scripts/rune/QUALIFICATION.md), [`scripts/rune/web-README.md`](../scripts/rune/web-README.md) and [Contributing](../CONTRIBUTING.md) — and reuse the established method. New test infrastructure is a last resort and needs an argument for why the existing methods do not fit.

New drivers, probes and test scripts are documented in the same method documents, in the same change that introduces them. Review checks this: a test that exists but is not documented where the project documents such tests is an unfinished change.
