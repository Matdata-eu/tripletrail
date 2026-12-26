- With `--auth-config`, `/$/ready` names a dataset only to callers who may see it; for the others the
  answer has `hidden`, how many it leaves out. The status codes do not change, so probes work as
  before. A script that reads the names on a closed server needs a key that reads the datasets, or
  one of the group `tripletrail:monitor`.
