- CSV files in Windows-1252 or Latin-1, as Excel on Windows saves them, can be imported: the
  Import page and the CSV import of Records find out, and the Import page lets you change the
  encoding. `charset=windows-1252` (or `ISO-8859-1`) names it for CSV and text files in a lift
  query, and the error for a file that is not in UTF-8 says what to do (#2051).
