- A JSON-LD file that names a remote context (`"@context": "https://schema.org/"`) is refused with a
  message that names the context and says what to do: TripleTrail does not fetch it, so put the
  context in the file, or convert the file to Turtle or N-Triples first. Before, the message was "No
  LoadDocumentCallback has been set to load remote contexts" (#1768).
