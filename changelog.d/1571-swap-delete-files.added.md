- A swap with `release=true` takes `delete-files=true` to remove the old target's directory once it
  is idle, by the rules of `DELETE /$/datasets/{name}?delete-files=true`, so that each release does
  not leave one behind (#1571). Without `release=true`, `delete-files=true` on a swap is a `400`.
