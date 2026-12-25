- The Map page, asking for a tile within a moment of a write, could keep it as it was before
  that write, until the next one or a reload. It now asks again once the server's map is up to
  date, which `/{ds}/tiles/version` says with `tilesBehind` (#2184).
