- The first map, list of collections or class list after a write no longer waits while the server
  looks for other ways to a geometry, when every feature of a class has one already. With a way
  over `geo:sfWithin` that search took longest: about 1.5 of 1.6 s with 20,000 features, and it
  grew with the data.
