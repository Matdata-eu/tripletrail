- Single sign-on (TripleTrail Enterprise): with `"signOutAtProvider": true` in an issuer's `browser`,
  **Sign out** also signs the browser out at the identity provider, so the next person at a
  shared computer has to sign in there (enterprise#202). Off by default: register
  `https://<your server>/$/sso/signed-out` at the provider first. See
  [signing out at the provider too](docs/server.md#signing-out-at-the-provider-too).
