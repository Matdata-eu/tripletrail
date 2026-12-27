- **REST API, Records:** deleting a record, or setting a key to `null`, also removes the triples of
  a nested blank node without a type or node shape (`ex:contact [ ex:phone … ]`), which stayed in the
  dataset with nothing linking to them. A nested node that something else links to stays, and
  `?dry=true` and the delete dialog say so (`stays.nested`) (#2412).
