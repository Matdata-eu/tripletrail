- A read replica that restarts, or a server that was killed, is ready soon also while writes go
  on without a pause: what is written while the spatial index is built is added to it. Before, no
  index was kept until the writes paused, and each spatial query built one for itself (#2434).
