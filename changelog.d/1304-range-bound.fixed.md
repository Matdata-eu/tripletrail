- A range bound (`minInclusive`, `minExclusive`, `maxInclusive`, `maxExclusive`) set through
  `POST /$/datasets/{ds}/shapes/edit` or the Shapes page must be a value of the property's
  datatype: `"abc"` on an `xsd:integer` answers `400` naming the constraint and saves nothing,
  instead of flagging every record. A good bound is written typed (`"200"` as `200`). The Shapes
  page shows the message under the box and keeps the value out of the draft (#1304).
