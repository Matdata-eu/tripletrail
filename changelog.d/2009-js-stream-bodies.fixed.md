- JavaScript client: `graphs.put` and `graphs.post` take a stream in Node, such as
  `fs.createReadStream(path)`, so that a large file loads without being read into memory. It threw
  a `TypeError` (#2009).
