- The Records page names the graph that a new or an imported record goes to, on a dataset whose
  default graph is the union of its named graphs, and proposes the one that holds the class's
  records. Before, such a record went to the default graph without a word, where a colleague who
  may read only the class's graph did not see it, and someone who may write only that graph could
  not create one. `POST /{ds}/api/import` takes `graph`, `GET /{ds}/search/graphs?class=` lists the
  graphs, and the refusal now says "You may not write to the default graph" (#2417).
