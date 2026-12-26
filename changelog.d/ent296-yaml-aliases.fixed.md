- Every YAML file that TripleTrail reads (configuration, pipelines, tests, YARRRML mappings) has the
  limit that Facade-X had: its aliases may make at most 100,000 nodes, and a file past that is
  refused with a message that names the line. The length of texts counts too.
