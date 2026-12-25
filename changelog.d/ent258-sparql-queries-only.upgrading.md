- **`/{dataset}/sparql` takes queries only**, as on Fuseki. A client that sends updates there gets
  `400` (a form) or `415` (`application/sparql-update`): have it send them to `/{dataset}/update`.
  `/{dataset}` still takes both, for a client that has one address for queries and updates. A MatGUI
  of your own that saves queries in a dataset is one: give its workspace the address `/{dataset}`.
