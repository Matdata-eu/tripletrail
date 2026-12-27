# The answers of Apache Jena to SHACL shapes

`cargo test -p tripletrail --test shacl_answers` validates random and hand-written data against
random and hand-written shapes, and compares the results with the ones that Apache Jena gave: the
focus node, path, value, constraint component, severity and shape of each. It also compares all the
ways to validate with each other: in memory, in the store, one node at a time, over two graphs, and
a store that refuses the writes that add a violation. `cargo test -p tripletrail-server --test
shacl_ways` does the same through the server and the command line. Jena is only needed to write new
answers.

Oxigraph's store keeps numbers and booleans by value (`"01"` as `1`), so there the results are
compared with those in memory of the shapes and data in that form.

| File | What |
|---|---|
| `cases.py` | makes the cases: shapes, data and two changes of the data |
| `Jena.java` | adds Jena's results to them |
| `cases.jsonl` | the cases with the results, one on each line |
| `differences.txt` | the results that are not Jena's, each under its reason |
| `rows.rs` | reads the cases, for both tests |
| `third.py` | puts pySHACL's results in the place of Jena's |

SHACL-SPARQL, the rules and SHACL 1.2 are not compared. The random cases leave out what is known to
differ and is in a case of its own, such as `sh:closed` on a property shape, NaN, and shapes that
refer to themselves.

## When the test fails

- **A result differs**: correct the validator. If the difference is meant, add the result to
  `differences.txt` under its reason, and to
  [the list for users](../../../../docs/validation-and-reasoning.md#compared-with-other-validators)
  if they notice it.
- **No longer different**: take the line out of `differences.txt`.
- **A way to validate gives something else than another**: that is always a fault.

## Writing the answers

The results in the repository are from Apache Jena 6.4.0 on Java 21, checked by hand against
pySHACL 0.40.2 with rdflib 7.6.0 where they were not ours. With Jena's binary distribution in
`$JENA`:

```sh
python3 cases.py > /tmp/cases.jsonl
java -cp "$JENA/lib/*" Jena.java /tmp/cases.jsonl cases.jsonl
```

Another version may give other results, so look at the difference in git before you commit.

To look for new differences, compare 2,000 other random cases (the last number picks them), which
takes about a minute. What `differences.txt` has no line for is printed:

```sh
python3 cases.py random 2000 7 > /tmp/cases.jsonl
java -cp "$JENA/lib/*" Jena.java /tmp/cases.jsonl /tmp/answers.jsonl
SHACL_CASES=/tmp/answers.jsonl cargo test -p tripletrail --test shacl_answers
SHACL_CASES=/tmp/answers.jsonl cargo test -p tripletrail-server --test shacl_ways
```

For pySHACL's opinion (`pip install pyshacl==0.40.2`), whose results the test then calls Jena's. It writes some
literals in another form (`"1"^^xsd:boolean` as `true`), which then show as differences too:

```sh
python3 third.py /tmp/answers.jsonl > /tmp/third.jsonl
SHACL_CASES=/tmp/third.jsonl cargo test -p tripletrail --test shacl_answers
```
