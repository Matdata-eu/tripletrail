- The Import page takes a key column only when it is unique in the whole file, not only in the first
  1,000 records, so rows that share a key further down no longer become one record. When you choose
  such a column yourself, the page says how many rows share a value, and a row without one gets its
  row number (#2046).
