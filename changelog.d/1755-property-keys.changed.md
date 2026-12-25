- The REST API, GraphQL and Search give a property without `tts:key` one key, the same at every
  load and with or without a shape on it (#1735, #1753, #1755). Set `tts:key` to keep an old key.
  These keys change, only for properties of your own shapes that have no `tts:key`:
  - A property has its local name as written, as it has without a shape: `hasOperator`, `isOpen` and
    `is-part-of`, where they were `operator`, `open` and `partOf`. A plain SHACL shape on `ex:isOpen`
    no longer gives each record both `isOpen` and `open`.
  - The inverse of a property has `_inverse` after it: `from_inverse`, where it was `from`.
  - A longer path has its `sh:name` in lower camel case (`lockCode`), else the name of its last
    property (`asWKT`), where it was `p` and a number that could change at each load. A path that
    gives neither, or a key that is taken, is left out.
