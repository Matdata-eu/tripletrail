- Describe pages no longer wait for the whole dataset profile to be made again after every
  write: they answer with the profile kept from before the write, and one new profile is
  made in the background once the dataset has had no write for 2 seconds. On a large dataset
  written to every few seconds, pages had taken 10 to 16 seconds each (#1539).
  `GET /$/datasets/{name}/profile` still answers the profile of the current data.
