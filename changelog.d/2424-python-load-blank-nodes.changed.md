- **Python, a change in behaviour:** `Engine.load` and `bulk_load` give each document its own blank
  nodes, as pyoxigraph, `tripletrail load` and the server's uploads do. Before, `_:b0` of two files
  became one node, and counts and sums over them were too large. Pass `rename_blank_nodes=False` to
  keep the labels, for example to load a dump in parts (#2424).
