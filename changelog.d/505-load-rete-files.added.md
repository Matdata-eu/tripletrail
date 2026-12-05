- `tripletrail load` reads `.rete` files (#505), the single-file RDF format of the
  [rete](https://github.com/caviri/rete) project (formats `0x07` and `0x08`), as it reads
  N-Quads: named graphs keep their names, `--from-graph` loads one of them, and the dictionary
  is read a chunk at a time so memory stays bounded. Graph Store uploads and the web UI's
  "Add data" take them too, known by their first bytes, up to a limit on their N-Quads text
  (413 past it). See [server.md](docs/server.md) and
  the guide's chapter 3.
