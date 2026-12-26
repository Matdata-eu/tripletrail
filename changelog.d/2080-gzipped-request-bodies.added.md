- The server reads request bodies sent with `Content-Encoding: gzip`, as Fuseki does: uploads,
  updates, queries and forms. The size limits hold for the unpacked body, and an encoding that it
  does not read answers 415 with the header's name (#2080).
