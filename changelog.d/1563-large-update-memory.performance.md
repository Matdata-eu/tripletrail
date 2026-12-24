- Updates that change millions of quads take less memory (#1563): the changes are held once, in a
  sorted list, from the operation to the commit. A `MOVE` of an 11-million-quad graph needs 0.9 GB
  more than the idle store (was 2.3 GB), and a `COPY` followed by a `DROP` of 8 million quads 0.7 GB
  (was 2.2 GB). Updates of up to a million quads work as before.
