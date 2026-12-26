- The Import page adds a file to the whole dataset (its default graph) or to a graph of its own, and
  offers the first while the dataset has no named graphs, so that the records of a spreadsheet are on
  the Records, Search, Explore and Map pages. When a class has records only in named graphs, those
  pages say which, and the map no longer keeps looking for them (`graph=default` in the import API,
  `graphs` in `/{ds}/search/classes`) (#2209).
