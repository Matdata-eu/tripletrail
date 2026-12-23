- A syntax error in a large N-Triples or N-Quads file is reported with its line in the file, not
  its line in the part of the file that was parsed on its own (#1579). `tripletrail load` and
  `serve --load` also name the file: `Error: bad.nt: Parser error at line 150001 …`.
