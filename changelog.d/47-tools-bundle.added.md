- `tripletrail tools-bundle DIR --endpoint URL` writes the tools app as static files for a web
  server of your own, and each release attaches them as `tripletrail-tools-<version>.tar.gz`.
  The files read from the server that `config.json` names, and say so when that server speaks
  another version of the tools API (`toolsApi` in `/~/config.json`) or does not answer (#47).
