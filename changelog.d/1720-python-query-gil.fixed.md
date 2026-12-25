- Python: other threads run while `Engine.query` evaluates a query. It held the GIL until the query
  was evaluated, so one slow query stopped every other request of a threaded web application, and
  queries on several threads ran one after another (#1720).
