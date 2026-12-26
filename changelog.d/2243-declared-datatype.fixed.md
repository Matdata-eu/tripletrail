- The datatype that a shape declares for a property holds for REST, GraphQL, Search, Records and
  the CSV import, also when a value in the data is of another type. One wrong value used to make
  a column of numbers text, so that each corrected number was saved with the wrong type. Records
  shows such a value in a text box, to be corrected (#2243).
