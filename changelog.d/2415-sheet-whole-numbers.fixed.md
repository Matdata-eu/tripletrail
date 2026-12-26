- Whole numbers in an Excel or ODS workbook are `xsd:integer` on the Import page, and others
  `xsd:decimal`, as from a CSV file, so asset 10000001 no longer becomes `…/1.0000001E7`. In a query
  of your own, the Facade-X option `spreadsheet.typed-numbers=true` does this (#2415).
