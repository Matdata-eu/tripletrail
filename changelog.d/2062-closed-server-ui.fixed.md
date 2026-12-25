- **The admin UI opens on a server without anonymous access.** With `"anonymous": false` a browser
  got a line of text and no way to give an API key. The pages and files of `/$/ui/` hold no data, so
  they now answer without credentials, as the tools app's do. The page asks for the key and shows what
  it may read. The APIs stay closed. (#2062)
