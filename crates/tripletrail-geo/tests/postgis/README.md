# The answers of PostGIS

`cargo test -p tripletrail-geo --test postgis_answers` calls every `st:` and `geof:` function that
PostGIS has too, and compares the values with the ones that PostGIS gave. PostGIS itself is only
needed to write new answers.

| File | What |
|---|---|
| `answers.txt` | the shapes, the calls and PostGIS's answers, written by `compare.py answers` |
| `differences.txt` | the calls with another answer here, each group under its reason |
| `not_compared.txt` | the functions that are not compared, each with the reason |
| `compare.py` | writes the answers, and compares random geometries on a running server |

Numbers agree to seven digits. Geometries agree when they draw the same in two dimensions: the
order of the points, Z and M, and a multi-geometry with one member instead of that member make no
difference. An answer of more than 400 characters is kept as its area, length and box.

## When the test fails

- **An answer differs**: correct the function. If the difference is meant, add the call to
  `differences.txt` under its reason, and to the list in
  [docs/spatial.md](../../../../docs/spatial.md#differences-from-postgis) if users notice it.
- **No longer different**: take the line out of `differences.txt`.
- **A function is missing**: add it to `compare.py` (`ONE`, `TWO`, `GEOF_ONE`, `GEOF_TWO` or
  `CALLS`) and write the answers again, or name it in `not_compared.txt`.

## Writing the answers

The answers in the repository are from PostGIS 3.4.2 with GEOS 3.12.1; the second line of
`answers.txt` has all versions. Another version gives other answers in places, so look at the
difference in git before you commit. On Debian or Ubuntu, `postgresql-16-postgis-3` has PostGIS and SFCGAL:

```sh
createdb postgis
psql postgis -c 'create extension postgis; create extension postgis_sfcgal'
PGDATABASE=postgis python3 compare.py answers
```

The random comparison needs a server with a dataset, and shapely:

```sh
PGDATABASE=postgis python3 compare.py random http://localhost:7878/ds/sparql 100
```

It prints the functions that differ, with how often and one example. Functions with a reason in
`differences.txt` show up as well, unless the line there is `NAME(*)`.
