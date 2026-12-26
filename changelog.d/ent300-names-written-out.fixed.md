- The memory for parsing a query, an update or an RDF document sent to the server is limited by its
  size: names of more than 256 bytes that prefixes, base addresses and JSON-LD contexts write out
  in full may take 32 MiB and 16 times the size of the text; past that the answer is `400`. Files
  that you load yourself are read as before.
