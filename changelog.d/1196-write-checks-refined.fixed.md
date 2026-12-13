- Writes to records are checked against a generated property refined on the Shapes page or in a
  customised set: every constraint the set's files state counts (a minimum set on the Shapes
  page is flagged now), the value list and counts found in the data do not (#1196). Customising
  no longer copies those (`sh:in`, `minCount`, `maxCount`) into the files; the readers keep
  taking them from the data, and the Shapes page shows them without **Remove**.
