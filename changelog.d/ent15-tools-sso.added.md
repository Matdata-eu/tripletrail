- The tools app at `/~/` signs in with single sign-on (Enterprise): a page opened without
  credentials goes through the provider and comes back to it, **Sign in** offers the provider
  beside a key, and a session that ends while a page is open signs in again. A sign-in that
  names no page comes back to the web UI the server has (`/~/` with `--ui tools`). Audit log
  lines name the client program (`app`, from `X-TripleTrail-Client`, such as `tools`).
