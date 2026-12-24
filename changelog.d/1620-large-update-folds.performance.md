- An update that changes one to four million quads takes less time (#1620): the commit writes
  several of the eight indexes at once again, as many as the memory of a smaller commit allows.
