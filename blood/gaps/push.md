# push

- Nothing is sent yet: `push.Crypto` has no production layer (P-256 keygen, ECDH and ES256, AES-GCM, HMAC, SHA-256). Unblocked by `cn.tls` on AWS-LC.
- `/api/push/*` is not mounted and no event reaches `Waiting`. Unblocked by `push.Crypto`, the device registry and sign-in (`auth`), and the OpenCode bridge. The integration then provides `Conversations`, `PairedDevices` and `Relevance`.
- Alerts are sent one after another, not four at once. Unblocked by the worker that runs them.
