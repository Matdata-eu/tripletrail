# The answers of pgRouting

`cargo test -p tripletrail --test pgrouting_answers` calls every `pgr:` function that pgRouting has
too, and compares the rows with the ones that pgRouting gave. pgRouting itself is only needed to
write new answers.

| File | What |
|---|---|
| `answers.txt` | the networks, the calls and pgRouting's answers, written by `compare.py` |
| `differences.txt` | the calls with another answer here, each group under its reason |
| `not_compared.txt` | the functions that are not compared, each with the reason |
| `compare.py` | writes the answers, for the networks in the repository or for others |

The eight networks are random and small: with one-way edges, closed directions, parallel edges and
loops, two parts, equal costs, costs of 0, and no circuits. pgRouting's own sample data is not used,
as its licence is another one.

Where several answers are right, such as two paths of the same cost, the test compares what they
must share: the cost, the vertices reached, the size of a tree or a matching, and that a path
follows edges of the network. `essence` in `../pgrouting_answers.rs` says what for each function.

## When the test fails

- **An answer differs**: correct the function. If the difference is meant, add the call to
  `differences.txt` under its reason, and to the list in
  [docs/routing.md](../../../../docs/routing.md#differences-from-pgrouting) if users notice it.
- **No longer different**: take the line out of `differences.txt`.
- **A function is missing**: add it to `ARGUMENTS` (or `WHOLE`) and `calls` in `compare.py` and
  write the answers again, or name it in `not_compared.txt`.

## Writing the answers

The answers in the repository are from pgRouting 3.6.1; the second line of `answers.txt` has all
versions. Another version gives other answers in places, so look at the difference in git before
you commit. On Debian or Ubuntu, `postgresql-16-pgrouting` has all that is needed, with psycopg2
for Python:

```sh
createdb pgrouting
psql pgrouting -c 'create extension pgrouting cascade'
PGDATABASE=pgrouting python3 compare.py
```

Some calls stop pgRouting's server, which then starts again: use a server of your own.

To look for new differences, compare forty other networks (the number at the end picks them):

```sh
PGDATABASE=pgrouting python3 compare.py random /tmp/answers.txt 7
PGROUTING_ANSWERS=/tmp/answers.txt cargo test -p tripletrail --test pgrouting_answers -- --nocapture
```

This prints how many calls of each function differ, and the calls. The reasons in
`differences.txt` are not looked at, so what they describe shows up as well.
