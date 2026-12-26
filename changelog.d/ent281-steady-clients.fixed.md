- Slow uploads hold up other requests less: a thread that waits for a request's body gets another in
  its place, up to 1,024 of them instead of 64.
