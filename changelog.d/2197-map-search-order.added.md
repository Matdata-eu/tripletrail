- `/{ds}/tiles/features` takes `sort=match` with a search (`q=`): the features whose label is the
  text come first, then the labels that start with it, then those with all its words, over all the
  collections together (#2197).
