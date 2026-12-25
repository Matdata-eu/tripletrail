- The index of the REST API (`/{ds}/api/v1`) counts the records that each class's list gives. It
  counted those of every graph, so a class with records only in named graphs had a count there and
  an empty list. Classes with a shape of the dataset's own have a `count` now too (#1738).
