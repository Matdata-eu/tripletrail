- The Import page drafts a query with every column for a long file too. It looked at the first
  2,000 triples, which for a table of 2,000 rows are only the links to its rows, so the draft
  lost columns and then came out empty. It now looks at the first 1,000 records, whole. ([#1758](https://github.com/Matdata-eu/tripletrail/issues/1758))
