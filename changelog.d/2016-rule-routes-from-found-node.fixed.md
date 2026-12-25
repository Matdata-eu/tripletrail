- SHACL validation runs a rule or constraint that routes from a node its pattern finds
  (`$this ex:at ?at` and then `pgr:start_vid ?at`), as `infer` does, instead of ending in an error
  (#2016).
