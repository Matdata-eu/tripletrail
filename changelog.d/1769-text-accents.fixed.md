- Full-text search finds text whose accents are stored as characters of their own (decomposed
  text, as macOS file names and many export tools write it), and folds more letters: `å`, `ø`,
  `ł`, `ß` (`ss`), `æ` (`ae`), `œ` (`oe`) and Greek accents, so `strasse` finds "Straße" and
  `μαρμαρο` finds "μάρμαρο". The label search of the map, the Search page and the REST API do the
  same. The index is made in memory, so there is nothing to rebuild (#1769).
