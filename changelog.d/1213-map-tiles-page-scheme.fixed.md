- The Map page draws its layers behind a proxy that ends TLS and passes the request on as plain
  HTTP (#1213): the style named the tiles `http://` on an `https://` page, which browsers block,
  so the layers listed their counts but drew nothing. Tiles of the page's own host are now asked
  by the page's own scheme. See [the server](docs/server.md#linked-data).
