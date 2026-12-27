- The Import page compares a file with the dataset before it writes (#2416). When records of the
  file are there already with other values, it says how many, and offers to replace the values
  instead of adding the new ones beside them. Adding stays the default. In the API: `POST
  /{ds}/import/{id}/compare`, and `replace=true` on `/run`. See
  [Import a file in the web UI](docs/guide/07-lifting.md#import-a-file-in-the-web-ui).
