- **Change in behaviour:** `--keep-alive-timeout` (60 seconds by default) also ends a request whose
  client is stuck: a body that brings less than 240 bytes a second over that time is answered
  408, and a connection whose client takes nothing of its answer for that long is closed. Uploads
  and downloads that keep moving are not cut off. `0` bounds neither, as before.
- **Change in behaviour:** a request line and its headers may be 1 MiB together. A longer one is
  answered 431.
