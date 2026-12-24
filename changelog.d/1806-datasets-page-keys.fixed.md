- On a server with `--auth-config`, the web UI's **Datasets** page lists the datasets a caller may
  read for every caller, with the figures they may see. It was empty for all but the
  `tripletrail:admin` and `tripletrail:monitor` groups, and asked an anonymous visitor for the
  admin token at once. The dialog now asks for an API key there, and only when one is needed; the
  **Server** page says which key it needs (#1806).
