- A dataset can show only the classes that have a shape: `generatedShapes=false` on
  `POST /$/datasets`, or later with `POST /$/datasets/{name}/generated-shapes`, hides the
  classes that no node shape of its pack or own set targets from the map, Search, Records, the
  OGC API, REST, GraphQL and the AI. SPARQL and the data are unchanged, and a store backup carries
  the setting. A plain SHACL shape with its own IRI now counts as declaring its class where a
  set hides the generated shapes with `tts:hidesGenerated` (#1481).
