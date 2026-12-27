- A dataset can leave the collections without a feature out of the OGC API's list (#2198):
  `POST /$/datasets/{name}/empty-collections?emptyCollections=false`. A collection is listed
  again after a write that gives it a feature. All are listed by default, as before.
