- While long queries keep every worker (`--threads`) busy, health checks (`/$/ping`, `/$/ready`,
  `/$/role/{name}`), replicas reading their leader's log, and writes no longer wait behind them.
- A request whose client offers another protocol next to HTTP/1.1 is answered in HTTP/1.1, and
  its connection stays open for the next one.
