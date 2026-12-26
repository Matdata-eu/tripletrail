- The full-text index is built and updated beside the requests, so other requests are answered in
  the meantime and a build goes on for the next search. A search that can't wait for it answers
  503 with `Retry-After` and says that the index is still being built.
