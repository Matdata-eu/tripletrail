- Row rules (TripleTrail Enterprise) that take more than half an hour to compute in the background
  are stopped, with a line in the log that names their shapes, and tried again half an hour
  later. They used to keep the server's cores busy for as long as they took.
