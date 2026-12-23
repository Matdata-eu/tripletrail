- `COPY`, `MOVE` and `ADD` sent to the server copy the graph by term id again, as #1534 meant
  them to: only updates limited to some graphs did. A commit of more than 65,000 changes also
  writes them to the write-ahead log in the order of the dictionary (#1602).
