- With a kept entailment (`--rdfs`, `--owl-rl`), a class has the same properties in Search, Records
  and the APIs as without it, and its links keep their target (#1773). Before, it also showed the
  properties of its sibling classes. What is inferred of its own records, such as a
  super-property, stays and is marked: `tts:inferred` in the generated shapes, `"inferred": true`
  in `/{ds}/search/classes`. Without an entailment too, a generated shape no longer takes over
  the generated properties of a superclass. See [Shapes](docs/server.md#shapes).
- A link to resources with several classes shows their names again in Search, Records, REST and
  GraphQL, instead of their IRIs (#1729). It leads to a class they all have, the most specific one.
