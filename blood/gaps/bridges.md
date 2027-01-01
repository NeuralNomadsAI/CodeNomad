# Telegram, Slack and Discord bridges

- In the running server, only the routes and the tasks' stop are tested: a message has never gone from Direct to a messenger and back there.
- A Slack or Discord connection attempt under way ends (15 s at most) before a new configuration or a stop is seen.
- A route's request under way is not cancelled when the caller's session ends.
