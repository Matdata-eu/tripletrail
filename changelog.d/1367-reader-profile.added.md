- `profile=` on the Search endpoints (`/{ds}/search/…`) and the describe and Linked Data pages
  (#1367): they read the node shapes of the profiles asked for and those in none, their links
  keep the profile, and an unknown profile is `400 Unknown profile <iri>`. A profile chooses
  shapes only: the data a caller reads is the same.
