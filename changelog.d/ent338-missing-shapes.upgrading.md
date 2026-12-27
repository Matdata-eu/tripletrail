- **A row rule that refers to something its policy files do not have is refused** (TripleTrail
  Enterprise), as any other policy file that cannot be enforced: a server does not start with it, a
  running one keeps the policies it has, and the **Access** page does not save it. That is a
  `sh:node`, `sh:property`, `sh:not`, `sh:and`, `sh:or` or `sh:xone` that names a missing shape, a
  property shape without `sh:path`, a misspelt `sg:` term as a value, and a `sg:hideProperties`
  shape without a `sh:property` of its own or that refers to other shapes. The error names the shape
  and what it misses. Try your policy files on a copy before you upgrade.
