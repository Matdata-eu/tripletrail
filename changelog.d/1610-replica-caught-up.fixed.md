- A read replica no longer says that it is caught up (`behindBytes` and `lagSeconds` 0) before its
  leader has told it how long the log is that it reads next: after a new base, a checkpoint of the
  leader, or a restart. `behindBytes` is null until then (#1610).
