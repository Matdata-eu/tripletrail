- Deleting recently added quads from a store of more than 16.8 million no longer rewrites every
  index in one commit while a merge runs in the background (#1576). Adding a graph of 500,000 quads
  to a store of 18 million and deleting it again in commits of 2,000, on one core, the longest
  commit took 2.6 s rather than 11.9 s. The log line of a slow commit now says how many indexes
  the commit rewrote in full, and why.
