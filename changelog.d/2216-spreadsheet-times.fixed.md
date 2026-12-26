- The Import page keeps the dates and times of a spreadsheet as they are: `07:30` is an `xsd:time`
  (it was a date in 1899), a day is an `xsd:date`, and a date with a time has no time zone (it was
  given UTC). In a query of your own, the Facade-X option `spreadsheet.typed-dates=true` does this
  (#2216).
