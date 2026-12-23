- A read replica gets past a transaction of any length. One whose log was longer than 1 GiB kept
  it asking its leader for the same bytes again and again, without an error, until it copied a
  new base. It now collects a long transaction in a file (`NAME.replica-log`) and applies it from
  there in one commit, without holding its text in memory; `collectedBytes` in its status says
  how far it is. A read over a slow link no longer fails for taking longer than `--follow-wait`
  and 5 seconds, and a log that ends inside a transaction is reported as an error (#1594).
- A read replica whose copy of a new base failed after the leader bulk loaded data asks for the
  base again. It went on reading the log after the load, and so served the dataset without the
  loaded data (#1594).
