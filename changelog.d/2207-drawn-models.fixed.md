- A link drawn in the Shapes page's Diagram takes the records of its target class only: text such
  as `hoofd` is refused or flagged instead of saved. Shapes that link with `sh:node` to a class's
  node shape are read as references as well, before and after the class has records (#2207).
- A class keeps the name that its shape gives it once it has records, in Search, Records, Explore
  and the map (#2227).
