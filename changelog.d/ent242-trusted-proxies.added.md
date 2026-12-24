- `auth.trustedProxies` lists reverse proxies whose `X-Forwarded-For` names the client, without
  trusting them to sign users in. List your ingress there, so that failed sign-ins and the limits
  of anonymous callers are counted per client. See
  [behind a reverse proxy](docs/server.md#behind-a-reverse-proxy).
