- Relation triples (`?a geo:sfIntersects ?b`) are planned with the `VALUES` and other triples of
  their group, as the FILTER form is: from 10 seed features on 5,000 squares, a single relation
  takes 10 ms (was 1.2 s) and a chain of two 22 ms (was 5.9 s).
