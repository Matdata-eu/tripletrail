- A shape set customised before 0.5.0 holds copies of the value lists and counts the data had
  then, and writes are now checked against them (#1196): a record written with a value the data
  did not have is flagged "Fails sh:in". Remove those constraints on the Shapes page
  (**Remove** in the property's Constraints), or customise the set again (`force=true`), to
  let them follow the data.
