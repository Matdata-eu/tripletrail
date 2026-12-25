- The web UI's Access page shows the users who sign in with a password, the admins of each dataset
  and name pattern, and when a key was last used as a local time. `GET /$/access` answers
  `readAllGraphs: true` for a policy that writes all graphs, as its callers read them too, and how
  many users are in each group (#1812).
