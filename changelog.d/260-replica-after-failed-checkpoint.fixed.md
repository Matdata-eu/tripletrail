- A replica no longer takes a log of its leader for finished at the length it had when a checkpoint
  failed. In rare cases it could miss the writes made after that (tripletrail-enterprise#260).
