# push

- Alerts are sent one after another, not four at once: a slow push service delays the next. Fan out in `push/worker.blood` when that is seen.
