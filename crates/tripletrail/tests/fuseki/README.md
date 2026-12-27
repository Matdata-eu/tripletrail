# The answers of Apache Jena to queries and updates

`cargo test -p tripletrail --test fuseki_answers` runs random and hand-written queries and updates,
and compares the answers with the ones that Apache Jena, the engine of Fuseki, gave: the rows, how
often each comes, and their order under `ORDER BY`. It also compares TripleTrail's two ways to
answer with each other: on ids, and by the evaluator alone. Jena is only needed to write new answers.

| File | What |
|---|---|
| `cases.py` | makes the cases: data, and queries or updates |
| `Jena.java` | adds Jena's answers to them |
| `cases.jsonl` | the cases with the answers, one on each line |
| `differences.txt` | the rows that are not Jena's, each under its reason |

The cases are every function and operator over values of every kind, `ORDER BY` and the aggregates,
patterns that once gave another answer than Jena's, and random patterns over random data. Not
compared: speed, the formats of results, what Fuseki adds to Jena (HTTP, `jena-text`, GeoSPARQL),
and Jena's own functions (`afn:`, `apf:`).

An `xsd:double` or `xsd:float` is compared by value, since Jena writes some in another form
(`1.0e0`). In the cases whose name starts with `values`, so are the other numbers, times and
durations. A blank node that is not in the data is `_`. A query that Jena itself fails on is left
out, such as one that puts a literal in the place of a predicate.

## When the test fails

- **An answer differs**: correct TripleTrail, for Fuseki's answer is the one that users expect. If the
  difference is meant, add the row to `differences.txt` under its reason, and to
  [the list for users](../../../../docs/guide/11-fuseki.md#answers-that-differ-from-fuseki) if they notice it.
- **No longer different**: take the line out of `differences.txt`.
- **On ids, and by the evaluator**: the two differ, which is always a fault.

## Writing the answers

The answers in the repository are from Apache Jena 6.4.0 on Java 21, in memory. With Jena's binary
distribution in `$JENA`:

```sh
python3 cases.py > /tmp/cases.jsonl
java -cp "$JENA/lib/*" Jena.java /tmp/cases.jsonl cases.jsonl
```

Another version may give other answers, so look at the difference in git before you commit.

Before a release, compare 5,000 other random cases (the last number picks them), which takes about a
minute. What `differences.txt` has no line for is printed:

```sh
python3 cases.py random 5000 7 > /tmp/cases.jsonl
java -cp "$JENA/lib/*" Jena.java /tmp/cases.jsonl /tmp/answers.jsonl
FUSEKI_CASES=/tmp/answers.jsonl cargo test -p tripletrail --test fuseki_answers
```

Some of those are expected, and are no fault:

- a path from a value that another pattern binds, such as `VALUES ?a { 1 } ?a ex:p* ?b`;
- a blank node or a literal that a variable of an `EXISTS` puts in the place of a predicate;
- `SUM` of a single number, which Jena gives with the type and the text of that number (`"01"`,
  `xsd:int`);
- a row that Jena loses: one of two equal rows of a `VALUES` beside a `SELECT DISTINCT`, or the second
  half of `(ex:p/^ex:r)|^(ex:p/ex:r)`;
- a path of zero steps from a fixed term in `GRAPH ?g`: a row for each named graph takes three to four
  times as long, on 1,000 and on 20,000 graphs (#2586).
