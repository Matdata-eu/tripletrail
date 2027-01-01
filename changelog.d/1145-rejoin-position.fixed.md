- A leader that was replaced and comes back as a follower drops every write of its own that the new leader
  doesn't have. One that was still being written to disk at that moment could stay, so that the member
  held data that the others didn't. No client was told that such a write had succeeded.
