- On a full disk a write is refused with `507` and a text that says so, and nothing of it is there
  after a restart. A write that failed half way could be completed by the next one, or come back
  when the server started again. The server no longer reports an internal error, stops cleanly, and
  a start that fails ends the process with the reason instead of leaving the dataset "still being
  opened". A bulk load that cannot be saved is undone, and a checkpoint that cannot be written
  leaves no files behind (tripletrail-enterprise#260).
