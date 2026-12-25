- The Map page's *Colour by* draws the colours of its key when a property has the same value in two
  datatypes, such as `160` and `"160"`: every feature stayed in the layer's own colour. The key and
  the filters list such a value once, and `/{ds}/tiles/facets` answers it once with its counts added
  up (#1727).
