- `COPY`, `MOVE` and `ADD`, and `DROP` and `CLEAR`, work on term ids instead of decoding
  every quad of the graph, and a commit of more than about a million changes builds its
  indexes one after another. A `MOVE` of a 3-million-quad graph took 11 s and 0.9 GB more than
  the idle store, down from 71 s and 2.6 GB. Building the indexes one at a time makes the
  apply step of such a commit slower (1.4 s to 3.1 s for a `COPY` of 3 million quads) (#1534).
