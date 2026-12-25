- A map that moved to new data within a moment of a write could keep a tile from before it,
  until the next write or a reload: the page now asks it again once the server has caught up.
  `/{ds}/tiles/version` says when with `tilesBehind` (#2070).
