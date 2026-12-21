- The class list of the Explore, Search and Records pages (`/{ds}/search/classes`) no longer
  makes the dataset's shapes and map collections again inside the request after a write
  (#1466): they are made in the background, and a request waits at most a second for them
  before it answers the list from before the write. On RINF of eight countries the first list
  after a write took 19-32 s and now takes 1.1-1.4 s.
