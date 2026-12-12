- Records: **Import CSV** creates or changes records of a class from a CSV file (#1155): map
  its columns to the class's keys, **Check** says per row what would be created, changed or
  rejected and what would break the shapes, and **Import** writes every row in one transaction.
  The page uses the new `POST /{ds}/api/import` (`?dry=true` for the check). See
  [the Records page](docs/guide/10-maps-and-apis.md#edit-a-record).
