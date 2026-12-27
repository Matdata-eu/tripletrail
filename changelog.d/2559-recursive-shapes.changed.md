- A SHACL shape that refers to itself no longer reports valid data: two persons who know each
  other both conform to "whoever a person knows is a valid person", and so do lists of more than
  20 items and chains of any length. Before, a node did not conform 64 shapes down. See
  [shapes that refer to themselves](docs/validation-and-reasoning.md#shapes-that-refer-to-themselves)
  (#2559).
